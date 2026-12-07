//! Selected native workstation destinations. Topology presentation belongs to Intel Web.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use fleetworks_contracts::capabilities::Capabilities;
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
use rune_kit::Collapsible;
use rune_kit::Dialog;
use rune_kit::Kit;
use rune_kit::SegmentedControl;
use rune_kit::TextInput;

use crate::accessibility::ViewPreferences;
use crate::app::DossierFacet;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::brain::Association;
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
    if !state.connected() {
        return workstation(state, cx, kit, layers);
    }
    match state.page {
        Page::Workstation | Page::Workspaces | Page::Profile => workstation(state, cx, kit, layers),
        Page::Brain if state.analysis_supported() && state.analysis.data.is_some() => {
            crate::analysis_views::data_page(state, cx, kit, layers)
        }
        Page::Brain if state.bbk.data_open => crate::bbk_timeline::view(state, cx, kit),
        Page::Brain => brain(state, cx, kit),
        Page::Apps => crate::bbk_views::apps_page(state, cx, kit),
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
            .padding(if compact { 9.0 } else { 12.0 })
            .gap(4.0)
            .child(
                rune::icon(glyph, 16.0)
                    .color(if selected {
                        kit.c.bg_accent
                    } else {
                        kit.c.icon_muted
                    })
                    .a11y_hidden(),
            )
            .child(heading(title, kit).a11y_hidden())
            .child(quiet(description, kit).selectable(false).a11y_hidden());
        if !busy {
            option = option
                .hover(kit.c.layer_03)
                .on_press(move |state: &mut State| state.set_backend_kind(kind));
        }
        options = options.child(material::choice_tile(option, selected, preferences));
    }
    material::responsive_card(
        rune::col()
            .padding(if compact { 8.0 } else { 16.0 })
            .gap(10.0)
            .child(ui_components::section_header(
                &icons::SERVER,
                "Backend type",
                None,
                None,
                None,
                kit,
            ))
            .child(options),
        compact,
        preferences,
    )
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
    let mut body = rune::col()
        .padding(16.0)
        .gap(12.0)
        .key("local-backend-card")
        .child(ui_components::section_header(
            &icons::WORKSTATION,
            "Embedded backend",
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
        ))
        .child(
            quiet(
                format!(
                    "Private 0700 state directory: {}",
                    state.local_state_dir_label()
                ),
                kit,
            )
            .key("local-state-dir"),
        );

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
            .children(diagnostics)
            .child(ui_components::async_status_strip(
                "connection-status",
                "Connected to the embedded backend",
                "Private Unix socket verified",
                false,
                StatusTone::Ok,
                preferences,
                kit,
            ))
            .child(registration_status(state, preferences, kit));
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
        .icon(&icons::WORKSTATION)
        .finish(MetalFinish::GoldCta)
        .busy(connecting || saving_resources)
        .disabled(connecting || saving_resources)
        .on_press(|state: &mut State| state.connect_local())
        .build(kit, preferences, pointer_ref);
        let actions = if narrow {
            rune::col().w_full().gap(8.0)
        } else {
            rune::row().w_full().gap(8.0)
        }
        .child(start_btn)
        .child(switch_to_distributed(state, preferences, kit));
        body = body
            .child(actions)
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
    scroll(body, "gateway-setup-body")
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
            .fill(theme::hex(theme::SURFACE).alpha(0.20))
            .border_gradient(
                1.0,
                theme::hex(theme::LIGHT_SURFACE_GLOW).alpha(0.05),
                theme::hex(theme::BORDER_SUBTLE).alpha(0.28),
            )
    }
}

fn switch_to_distributed(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Switch to Distributed")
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
    let active_step = if state.connected() {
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

    let header = ui_components::section_header(
        &icons::KEY,
        "Setup Gateway",
        Some(if state.is_local_backend() {
            "Start the bundled companion to connect over a private local socket."
        } else if cfg!(target_os = "macos") {
            "Pair once via macOS Keychain. Accepted jobs persist independently."
        } else {
            "Pair once via your system keyring or for this session. Accepted jobs persist independently."
        }),
        Some(ui_components::status_pill(
            match active_step {
                2 => {
                    if state.is_local_backend() {
                        "Ready"
                    } else {
                        "Paired"
                    }
                }
                1 => {
                    if state.is_local_backend() {
                        "Starting"
                    } else {
                        "Pairing"
                    }
                }
                _ => {
                    if state.is_local_backend() {
                        "Embedded setup"
                    } else {
                        "Origin Setup"
                    }
                }
            },
            None,
            match active_step {
                2 => StatusTone::Ok,
                1 => StatusTone::Accent,
                _ => StatusTone::Neutral,
            },
            kit,
        )),
        None,
        kit,
    );

    let mut body = rune::col()
        .gap(14.0)
        .children((!in_dialog).then_some(header))
        .child(ui_components::stage_stepper(
            "gateway-setup-stepper",
            if state.is_local_backend() {
                &["Embedded backend", "IPC handshake", "Backend ready"]
            } else {
                &["Origin URL", "Workstation Pair", "Gateway Ready"]
            },
            active_step,
            preferences,
            kit,
        ));
    if state.connected() {
        body = body.children(crate::readiness_cards::setup_primary_issue(
            state,
            preferences,
            kit,
        ));
    }
    let backend_mode = (!in_dialog && !state.startup.active()).then(|| {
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
                .padding(24.0)
                .radius(20.0)
                .gap(10.0)
                .child(ui_components::section_header(
                    &icons::SERVER,
                    "Gateway URL",
                    Some(if cfg!(target_os = "macos") {
                        "Target API origin for keychain-bound requests"
                    } else {
                        "Target API origin for keyring-bound requests"
                    }),
                    None,
                    None,
                    kit,
                ))
                .child(origin),
            preferences,
        )
        .key("gateway-url-card");
        let access = pairing_status(
            state,
            compact,
            pairing_first.then_some(state.connection.origin.text.as_str()),
            in_dialog,
            preferences,
            kit,
        );
        body = if pairing_first {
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
    let mut body = rune::col()
        .padding(24.0)
        .radius(20.0)
        .gap(12.0)
        .key("pairing-status-card")
        .child(
            rune::col()
                .gap(4.0)
                .child(ui_components::section_header(
                    &icons::SHIELD_CHECK,
                    "Gateway access",
                    None,
                    None,
                    None,
                    kit,
                ))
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
            PairingStage::Waiting(challenge) => body
                .child(ui_components::async_status_strip(
                    "pairing-waiting",
                    "Waiting for gateway approval",
                    if crate::pairing::local_review_handoff_configured(
                        &state.connection.origin.text,
                    ) {
                        "Confirm the matching values in the local approval prompt."
                    } else {
                        "Share this approval code with your gateway operator."
                    },
                    true,
                    StatusTone::Warn,
                    preferences,
                    kit,
                ))
                .child(distributed_setup_surface(
                    rune::col()
                        .padding(12.0)
                        .gap(6.0)
                        .radius(8.0)
                        .child(quiet("Approval code", kit))
                        .child(
                            rune::text(challenge.approval_code.clone())
                                .key("pairing-approval-code")
                                .font(kit.ty.body_medium)
                                .color(theme::hex(theme::ACCENT_HIGHLIGHT))
                                .selectable(true),
                        )
                        .child(quiet("Pairing request", kit))
                        .child(quiet(challenge.pairing_id.clone(), kit).key("pairing-request-id")),
                    preferences,
                ))
                .child(
                    rune::row().child(
                        ActionButton::new("Pair again")
                            .key("pairing-restart-waiting")
                            .icon(&icons::REFRESH)
                            .finish(MetalFinish::ObsidianPill)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.restart_pairing();
                                reveal_compact_pairing(compact, state, tx);
                            })
                            .build(kit, preferences, pointer_ref),
                    ),
                ),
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
    if !matches!(state.pairing.stage, PairingStage::Idle) || state.connected() {
        body = body.child(
            ActionButton::new("Change gateway URL")
                .key("pairing-change-origin")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(|state: &mut State, tx| {
                    state.disconnect();
                    // Reveal on the next poll, after the URL card returns to its edit position.
                    state.reveal_control("gateway-origin");
                    tx.wake_after(Duration::ZERO);
                    tx.focus("gateway-origin", tx.by_keys());
                })
                .build(kit, preferences, pointer_ref),
        );
    }
    distributed_setup_surface(body, preferences)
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
const WORKSTATION_CHEVRON: &str = "workstation-folder-chevron";
const CONNECT_CHEVRON: &str = "workstation-connection-chevron";
const CONNECT_SEED_ACTORS: &str = "workstation-connection-seed";
const WORKSTATION_AVATAR_SIZE: f32 = 44.0;
const WORKSTATION_ACTION_GAP: f32 = 6.0;
const WORKSTATION_CONTROL_INSET: f32 = 20.0;
const WORKSTATION_CONTROL_BOTTOM: f32 = 14.0;
pub(crate) const CONNECT_EMBEDDED: &str = "workstation-connection-embedded";
pub(crate) const CONNECT_DISTRIBUTED: &str = "workstation-connection-distributed";
pub(crate) const STOP_EMBEDDED_CANCEL: &str = "stop-embedded-cancel";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkstationMenu {
    Folder,
    Connection,
}

impl State {
    fn toggle_workstation_menu(&mut self, menu: WorkstationMenu, tx: &mut rune::Tx) {
        let opening = self.workstation_menu != Some(menu);
        let focus = match (menu, opening) {
            (WorkstationMenu::Folder, true) => CHOOSE_WORKSTATION_FOLDER,
            (WorkstationMenu::Folder, false) => WORKSTATION_FOLDER_TOGGLE,
            (WorkstationMenu::Connection, true) if !self.connection_action_pending() => {
                if self.is_local_backend() {
                    CONNECT_EMBEDDED
                } else {
                    CONNECT_DISTRIBUTED
                }
            }
            (WorkstationMenu::Connection, _) => WORKSTATION_CONNECTION_TOGGLE,
        };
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

    fn connection_action_pending(&self) -> bool {
        self.local_backend.stopping || self.connection.status == ConnectionStatus::Connecting
    }

    fn uses_embedded_workstation_layout(&self) -> bool {
        // The initial offline view defaults to the workstation folder chooser.
        self.is_local_backend()
            || (!self.connected() && !self.connection_profiles.embedded_target_selected)
    }

    fn toggle_embedded_from_status(&mut self, tx: &mut rune::Tx) {
        if self.connection_action_pending() {
            return;
        }
        if self.active_embedded_backend() {
            self.request_stop_embedded_confirmation(tx);
        } else {
            self.open_workstation_setup_from(Some(WORKSTATION_CONNECTION_TOGGLE), tx);
        }
    }

    pub(crate) fn restore_workstation_scroll(&self, tx: &mut rune::Tx) {
        self.workstation_status.restore_scroll(tx);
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
        && (!state.connected()
            || matches!(
                state.page,
                Page::Workstation | Page::Workspaces | Page::Profile
            ))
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
        .child(workstation_actions(state, preferences, kit))
        .children(
            state
                .connection_profiles
                .embedded_target_selected
                .then(|| workstation_connection_control(state, preferences, kit)),
        )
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

fn workstation_actions(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let expanded = state.workstation_menu == Some(WorkstationMenu::Folder);
    let tone = match crate::readiness_cards::connect_health(state).1 {
        StatusTone::Ok => StatusTone::Info,
        StatusTone::Err => StatusTone::Warn,
        tone => tone,
    };
    let avatar = workstation_button(
        ActionButton::icon_only("Workstation", &icons::WORKSTATION)
            .key(WORKSTATION_FOLDER_TOGGLE)
            .finish(MetalFinish::FracturedAvatar(tone)),
        preferences,
        kit,
        |state, tx| state.toggle_workstation_menu(WorkstationMenu::Folder, tx),
    )
    .help("Workstation")
    .expanded(expanded);
    let controls = rune::row()
        .key("workstation-folder-controls")
        .role("group")
        .label("Workstation controls")
        .gap(WORKSTATION_ACTION_GAP)
        .center_y()
        .child(avatar)
        .children(expanded.then(|| {
            if state.uses_embedded_workstation_layout() {
                embedded_folder_options(state, preferences, kit)
            } else {
                workstation_folder_options(preferences, kit)
            }
        }));
    rune::el()
        .key("workstation-control-strip")
        .pin(
            Some(WORKSTATION_CONTROL_INSET),
            None,
            None,
            Some(WORKSTATION_CONTROL_BOTTOM),
        )
        .child(
            rune::row()
                .key("workstation-status-actions")
                .padding(WORKSTATION_ACTION_GAP)
                .child(controls),
        )
}

fn workstation_connection_control(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let (health, tone) = crate::readiness_cards::connect_health(state);
    let expanded = state.workstation_menu == Some(WorkstationMenu::Connection);
    let label = format!("Connect · {health}");
    let avatar = workstation_button(
        ActionButton::icon_only(&label, &icons::CONNECT)
            .key(WORKSTATION_CONNECTION_TOGGLE)
            .finish(MetalFinish::FracturedAvatar(tone)),
        preferences,
        kit,
        |state, tx| state.toggle_workstation_menu(WorkstationMenu::Connection, tx),
    )
    .help(label)
    .expanded(expanded);
    rune::el()
        .key("workstation-connect-strip")
        .pin(
            None,
            None,
            Some(WORKSTATION_CONTROL_INSET + WORKSTATION_ACTION_GAP),
            Some(WORKSTATION_CONTROL_BOTTOM + WORKSTATION_ACTION_GAP),
        )
        .size(WORKSTATION_AVATAR_SIZE, WORKSTATION_AVATAR_SIZE)
        .child(avatar)
        .children(expanded.then(|| workstation_connection_actions(state, preferences, kit)))
}

fn workstation_connection_actions(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let (power_label, power_tone) = if state.local_backend.stopping {
        ("Stopping Embedded", StatusTone::Err)
    } else if state.active_embedded_backend() {
        ("Stop Embedded", StatusTone::Err)
    } else {
        ("Start Embedded", StatusTone::Ok)
    };
    let power = workstation_button(
        ActionButton::icon_only(power_label, &icons::POWER)
            .key(CONNECT_EMBEDDED)
            .finish(MetalFinish::FracturedAvatar(power_tone))
            .disabled(state.connection_action_pending()),
        preferences,
        kit,
        State::toggle_embedded_from_status,
    )
    .help(power_label);
    let distributed = !state.is_local_backend();
    rune::col()
        .key("workstation-connection-options")
        .role("group")
        .label(if distributed {
            "Backend and actor actions"
        } else {
            "Embedded backend actions"
        })
        .pin(Some(0.0), None, None, Some(WORKSTATION_AVATAR_SIZE))
        .pb(WORKSTATION_ACTION_GAP)
        .items_center()
        .gap(WORKSTATION_ACTION_GAP)
        .focus_return(WORKSTATION_CONNECTION_TOGGLE)
        .transition(crate::app::surface_transition(
            preferences.reduced_motion,
            Transition::offset(0.0, 12.0).combined(Transition::opacity()),
        ))
        .children(distributed.then(|| distributed_connection_button(state, preferences, kit)))
        .children(
            distributed
                .then(|| seed_actors_button(state, preferences, kit, WORKSTATION_CONNECTION_TOGGLE))
                .flatten(),
        )
        .child(power)
        .child(workstation_chevron(
            CONNECT_CHEVRON,
            kit.glyph.chevron_up,
            kit,
        ))
}

fn embedded_folder_options(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    rune::col()
        .key("workstation-folder-options")
        .role("group")
        .label("Workstation actions")
        .pin(Some(0.0), None, None, Some(WORKSTATION_AVATAR_SIZE))
        .pb(WORKSTATION_ACTION_GAP)
        .items_center()
        .gap(WORKSTATION_ACTION_GAP)
        .focus_return(WORKSTATION_FOLDER_TOGGLE)
        .transition(crate::app::surface_transition(
            preferences.reduced_motion,
            Transition::offset(0.0, 12.0).combined(Transition::opacity()),
        ))
        .children(
            (state.connected() && state.connection_profiles.embedded_target_selected)
                .then(|| distributed_connection_button(state, preferences, kit)),
        )
        .child(choose_workstation_folder_button(preferences, kit))
        .children(seed_actors_button(
            state,
            preferences,
            kit,
            WORKSTATION_FOLDER_TOGGLE,
        ))
        .child(workstation_chevron(
            WORKSTATION_CHEVRON,
            kit.glyph.chevron_up,
            kit,
        ))
}

fn workstation_folder_options(preferences: ViewPreferences, kit: &Kit) -> El {
    rune::row()
        .key("workstation-folder-options")
        .role("group")
        .label("Workstation actions")
        .center_y()
        .gap(WORKSTATION_ACTION_GAP)
        .focus_return(WORKSTATION_FOLDER_TOGGLE)
        .transition(crate::app::surface_transition(
            preferences.reduced_motion,
            rune::Transition::offset(-12.0, 0.0).combined(rune::Transition::opacity()),
        ))
        .child(workstation_chevron(
            WORKSTATION_CHEVRON,
            &icons::CHEVRON_RIGHT,
            kit,
        ))
        .child(choose_workstation_folder_button(preferences, kit))
}

fn workstation_chevron(key: &'static str, glyph: &'static rune::Icon, kit: &Kit) -> El {
    rune::icon(glyph, 14.0)
        .key(key)
        .color(kit.c.icon_muted)
        .a11y_hidden()
}

fn choose_workstation_folder_button(preferences: ViewPreferences, kit: &Kit) -> El {
    workstation_button(
        ActionButton::icon_only("Choose folder", &rune_kit::glyphs::FOLDER)
            .key(CHOOSE_WORKSTATION_FOLDER)
            .finish(MetalFinish::FracturedAvatar(StatusTone::Accent)),
        preferences,
        kit,
        |state, tx| state.open_workstation_setup_from(Some(WORKSTATION_FOLDER_TOGGLE), tx),
    )
    .help("Choose folder")
}

fn seed_actors_button(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    focus_return: &'static str,
) -> Option<El> {
    crate::readiness_cards::actor_catalog_needs_data(state).then(|| {
        workstation_button(
            ActionButton::icon_only("Seed actors", &icons::SEED)
                .key(CONNECT_SEED_ACTORS)
                .finish(MetalFinish::FracturedAvatar(StatusTone::Ok))
                .disabled(!crate::readiness_cards::can_seed_actor_catalog(state)),
            preferences,
            kit,
            |state, tx| {
                if crate::readiness_cards::can_seed_actor_catalog(state) {
                    state.open_actor_seed_wizard(tx);
                }
            },
        )
        .help("Seed actors")
        .focus_return(focus_return)
    })
}

fn distributed_connection_button(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let label = "Connect to a Distributed backend";
    workstation_button(
        ActionButton::icon_only(label, &icons::CLOUD)
            .key(CONNECT_DISTRIBUTED)
            .finish(MetalFinish::FracturedAvatar(StatusTone::Accent))
            .disabled(state.connection_action_pending()),
        preferences,
        kit,
        State::open_distributed_dialog,
    )
    .help(label)
}

pub(crate) fn workstation_connection_diagnostics(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let local = state.is_local_backend();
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

pub(crate) fn search_landing(search: El, bar_key: &'static str) -> El {
    rune::col()
        .w_full()
        .items_center()
        .pt(32.0)
        .gap(18.0)
        .child(rune::col().key(bar_key).w_frac(0.5).child(search))
}

const ACTOR_SEARCH: &str = "actor-search";
const ACTOR_CATALOG_TRIGGER: &str = "search-category-actors";
const DATA_RESULTS: &str = "actor-results";

fn brain(state: &State, cx: &mut Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    if state.actor_catalog_open {
        let back = ActionButton::new("Back to Data")
            .key("search-back")
            .icon(&icons::CHEVRON_LEFT)
            .finish(MetalFinish::Gunmetal)
            .on_press_tx(|state: &mut State, tx| {
                state.close_actor_catalog();
                tx.focus(ACTOR_CATALOG_TRIGGER, tx.focus_visible());
                tx.scroll_to_y(DATA_RESULTS, state.brain.results_scroll.get());
            })
            .build(kit, preferences, None);
        let body = rune::col()
            .child(
                rune::row()
                    .center_y()
                    .gap(12.0)
                    .flex_wrap()
                    .child(back)
                    .child(heading("Actors", kit).role("heading"))
                    .children(state.analysis_supported().then(|| {
                        crate::analysis_views::source_analyze(
                            fleetworks_contracts::analysis::DatasetKey::Actors,
                            "analysis-actors-analyze",
                            preferences,
                            kit,
                        )
                    })),
            )
            .child(actor_catalog_records(state, preferences, kit));
        let scrolled = Rc::new(Cell::new(false));
        let offset = Rc::clone(&scrolled);
        return scroll(body, "search-category-results")
            .on_scroll_offset(move |position| offset.set(position.offset[1] > 0.0))
            .on_at_bottom(move |state: &mut State, at_bottom| {
                // A page that fits may start at the bottom. It still offers Load more.
                if at_bottom && scrolled.get() && state.actor_catalog.continue_automatically() {
                    state.load_actor_catalog();
                }
            });
    }

    let search = TextInput::new(&state.brain.query)
        .label("Search actors")
        .placeholder("Search actors")
        .width(None)
        .on_edit(|state: &mut State| &mut state.brain.query)
        .on_change(|state: &mut State, tx| state.query_edited(tx))
        .on_key(|state: &mut State, event, tx| state.search_key(event, tx.key_repeat()))
        .on_submit(|state: &mut State, _| state.search_now())
        .build(kit)
        .key(ACTOR_SEARCH);
    let landing = search_landing(search, "search-landing-bar")
        .px(20.0)
        .pt(52.0)
        .gap(14.0)
        .child(
            rune::row()
                .key("data-collections")
                .role("list")
                .label("Data collections")
                .gap(8.0)
                .flex_wrap()
                .child(actor_catalog_avatar(kit))
                .children(
                    state
                        .apps_supported()
                        .then(|| crate::bbk_timeline::collection_avatar(kit)),
                )
                .children(
                    state
                        .analysis_supported()
                        .then(|| crate::analysis_views::collection_avatar(kit)),
                ),
        )
        .children(state.analysis_supported().then(|| {
            crate::analysis_views::import_button(state, "analysis-data-import", preferences, kit)
        }));
    let mut results = rune::col();
    if !matches!(state.brain.results, Load::Idle) {
        results = results.child(
            rune::col()
                .w_full()
                .gap(8.0)
                .child(heading("Actors", kit).role("heading"))
                .child(actor_search_results(state, preferences, kit)),
        );
    } else if state.analysis_supported() {
        results = results.child(crate::analysis_views::imported_datasets(
            state,
            preferences,
            kit,
        ));
    }
    let offset = Rc::clone(&state.brain.results_scroll);
    rune::col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(landing)
        .child(
            scroll(results, DATA_RESULTS)
                .on_scroll_offset(move |position| offset.set(position.offset[1])),
        )
}

fn actor_catalog_avatar(kit: &Kit) -> El {
    rune::col()
        .key(ACTOR_CATALOG_TRIGGER)
        .role("button")
        .label("Actors")
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .items_center()
        .w(86.0)
        .gap(6.0)
        .padding(6.0)
        .radius(8.0)
        .hover(kit.c.layer_02)
        .child(
            rune::row()
                .size(46.0, 46.0)
                .radius(23.0)
                .center()
                .fill(kit.c.layer_01)
                .border(1.0, StatusTone::Accent.border())
                .child(
                    rune::icon(&icons::BRAIN, 20.0)
                        .color(StatusTone::Accent.fg())
                        .a11y_hidden(),
                ),
        )
        .child(heading("Actors", kit).a11y_hidden())
        .on_press_tx(|state: &mut State, tx| {
            state.close_actor_catalog();
            state.actor_catalog_open = true;
            state.load_actor_catalog();
            tx.focus("search-back", tx.focus_visible());
        })
}

fn actor_search_results(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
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
                list = list.child(quiet("No matching actors.", kit).key("search-empty"));
            }
            for (index, hit) in response.rows.iter().enumerate() {
                list = list.child(actor_record(state, hit, Some(index), preferences, kit));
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
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let shadow_ref = (!preferences.matte()).then_some(&state.shadow_offset);
    let selected = index.is_some() && state.brain.highlighted == index;
    let expanded = state.brain.showing_detail
        && state.brain.selected_actor.as_deref() == Some(hit.actor_id.as_str());
    let id = hit.actor_id.clone();
    let key_id = id.clone();
    let tile = material::interactive_tile(
        rune::row()
            .w_full()
            .padding(8.0)
            .gap(8.0)
            .center_y()
            .child(ui_components::status_dot(
                if selected {
                    StatusTone::Accent
                } else {
                    StatusTone::Violet
                },
                preferences,
            ))
            .child(
                rune::col()
                    .grow(1.0)
                    .gap(2.0)
                    .child(
                        rune::text(hit.label.clone())
                            .font(kit.ty.ui_medium)
                            .color(theme::hex(theme::TEXT_PRIMARY)),
                    )
                    .child(quiet(
                        hit.summary
                            .clone()
                            .or_else(|| hit.actor_type.clone())
                            .unwrap_or_else(|| hit.actor_id.clone()),
                        kit,
                    )),
            )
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
            ),
        selected,
        if selected {
            StatusTone::Accent
        } else {
            StatusTone::Violet
        },
        preferences,
        pointer_ref,
        shadow_ref,
    )
    .key(format!("actor-hit-{}", hit.actor_id))
    .role("button")
    .label(hit.label.clone())
    .expanded(expanded)
    .focusable(true)
    .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
    .press(theme::hex(theme::SELECTION_SURFACE))
    .on_press(move |state: &mut State| state.toggle_actor_record(id.clone(), index))
    .on_key(move |state: &mut State, event, tx| {
        if event.key == rune::Key::Enter && event.mods == rune::Mods::default() {
            if !tx.key_repeat() {
                state.toggle_actor_record(key_id.clone(), index);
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
    if expanded {
        record = record.child(dossier(state, preferences, kit));
    }
    record
}

fn actor_catalog_records(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let catalog = &state.actor_catalog;
    let mut list = rune::col().w_full().gap(8.0);
    for hit in &catalog.rows {
        list = list.child(actor_record(state, hit, None, preferences, kit));
    }
    if let Some(error) = &catalog.error {
        list = list.child(line(error, kit).role("alert"));
    } else if catalog.busy && catalog.rows.is_empty() {
        return list.child(ui_components::skeleton_actor_results(preferences, kit));
    } else if catalog.rows.is_empty() {
        return list.child(quiet("No actors in the catalog.", kit));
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

fn dossier(state: &State, preferences: crate::accessibility::ViewPreferences, kit: &Kit) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let shadow_ref = (!preferences.matte()).then_some(&state.shadow_offset);
    let body = match &state.brain.dossier {
        Load::Idle => material::luminous_card(
            rune::col()
                .padding(12.0)
                .gap(8.0)
                .child(ui_components::section_header(
                    &icons::BRAIN,
                    "Actor dossier",
                    Some("Select an actor result to reveal intelligence attributes & links."),
                    None,
                    None,
                    kit,
                )),
            StatusTone::Neutral,
            false,
            preferences,
            pointer_ref,
            shadow_ref,
        ),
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
        Load::Ready(actor) => {
            let facet_idx = match state.brain_facet {
                DossierFacet::Overview => 0,
                DossierFacet::Associations => 1,
            };
            let facet_picker =
                SegmentedControl::new(&["Overview", "Associations"], Some(facet_idx))
                    .label("Dossier facet")
                    .fit()
                    .on_pick(|state: &mut State, index, _| {
                        state.brain_facet = if index == 1 {
                            DossierFacet::Associations
                        } else {
                            DossierFacet::Overview
                        };
                    })
                    .build(kit);

            let mut card_body = rune::col()
                .padding(12.0)
                .gap(12.0)
                .child(
                    rune::col()
                        .w_full()
                        .gap(10.0)
                        .child(
                            rune::col()
                                .grow(1.0)
                                .gap(4.0)
                                .child(heading(actor.display_name.clone(), kit).key("dossier-name"))
                                .child(
                                    rune::row()
                                        .gap(6.0)
                                        .child(ui_components::status_pill(
                                            actor.subtype.clone(),
                                            None,
                                            StatusTone::Violet,
                                            kit,
                                        ))
                                        .child(ui_components::status_pill(
                                            actor.identity_state.clone(),
                                            None,
                                            StatusTone::Cyan,
                                            kit,
                                        )),
                                ),
                        )
                        .child(facet_picker),
                )
                .child(quiet(actor.id.clone(), kit));

            match state.brain_facet {
                DossierFacet::Overview => {
                    card_body = card_body.child(line(
                        actor
                            .description
                            .clone()
                            .unwrap_or_else(|| "Description unavailable".into()),
                        kit,
                    ));
                    if !actor.aliases.is_empty() {
                        let mut alias_box = rune::col().gap(4.0);
                        for alias in actor.aliases.iter().take(50) {
                            alias_box = alias_box.child(line(alias.clone(), kit));
                        }
                        card_body = card_body.child(
                            Collapsible::new(format!("Aliases ({})", actor.aliases.len()), true)
                                .ghost()
                                .child(alias_box)
                                .build(kit),
                        );
                    }
                    if !actor.metadata.is_empty() {
                        let mut meta_box = rune::col().gap(4.0);
                        for field in actor.metadata.iter().take(50) {
                            meta_box = meta_box.child(quiet(
                                format!(
                                    "{}: {}",
                                    field.key,
                                    field.value.as_deref().unwrap_or("Unavailable")
                                ),
                                kit,
                            ));
                        }
                        card_body = card_body.child(
                            Collapsible::new(
                                format!("Attributes ({})", actor.metadata.len()),
                                true,
                            )
                            .ghost()
                            .child(meta_box)
                            .build(kit),
                        );
                    }
                }
                DossierFacet::Associations => {
                    for (name, rows) in [
                        ("Claims", &actor.claims),
                        ("Briefs", &actor.briefs),
                        ("Inferences", &actor.inferences),
                    ] {
                        card_body = card_body.child(associations(name, rows, kit));
                    }
                }
            }
            for gap in &actor.gaps {
                card_body = card_body.child(quiet(gap.clone(), kit));
            }
            if actor.truncated {
                card_body = card_body.child(quiet(
                    "The server bounded this dossier; some associated records are not loaded.",
                    kit,
                ));
            }
            material::luminous_card(
                card_body,
                StatusTone::Violet,
                false,
                preferences,
                pointer_ref,
                shadow_ref,
            )
        }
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

fn associations(label: &str, rows: &[Association], kit: &Kit) -> El {
    let mut body = rune::col()
        .gap(6.0)
        .child(heading(format!("{label} ({})", rows.len()), kit));
    for row in rows.iter().take(50) {
        body = body.child(line(
            format!("{} · {}", row.node.label, row.relationship.label),
            kit,
        ));
    }
    if rows.len() > 50 {
        body = body.child(quiet(
            "Additional loaded records are outside this bounded preview.",
            kit,
        ));
    }
    body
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

    use super::ACTOR_CATALOG_TRIGGER;
    use super::ACTOR_SEARCH;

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
    fn data_shows_actor_search_and_opens_the_catalog_from_the_keyboard() {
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
        assert!(runtime.find(ACTOR_SEARCH).is_some());
        assert!(runtime.find(ACTOR_CATALOG_TRIGGER).is_some());
        assert!(!runtime
            .accessibility_json()
            .to_string()
            .contains("Browse by date"));

        runtime.update(|_, tx| tx.focus(ACTOR_SEARCH, true));
        runtime.frame(0.02);
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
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
        assert!(runtime.find("search-category-results").is_some());
    }

    #[test]
    fn status_exposes_the_checklist_and_fixed_controls_at_both_sizes() {
        let assert_health = |runtime: &Runtime<State>, label| {
            let elements = runtime.elements();
            let trigger = elements
                .iter()
                .find(|element| {
                    !element.exiting && element.path.ends_with("/status-checks-toggle/trigger")
                })
                .expect("Health disclosure");
            assert_eq!(trigger.role, "button");
            assert_eq!(trigger.label.as_deref(), Some(label));
            let trigger_path = format!("{}/", trigger.path);
            assert!(elements.iter().any(|element| {
                !element.exiting
                    && element.path.starts_with(&trigger_path)
                    && element.key.as_deref() == Some("workstation-health-icon")
                    && !element.focusable
                    && element.visible[2] > 0.0
                    && element.visible[3] > 0.0
            }));
            assert!(elements.iter().any(|element| {
                !element.exiting
                    && element.path.starts_with(&trigger_path)
                    && element.text.as_deref() == Some("Health")
                    && element.visible[2] > 0.0
                    && element.visible[3] > 0.0
            }));
        };
        for size in [(1180.0, 780.0), (640.0, 480.0)] {
            let runtime = runtime(Page::Workstation, false, size);
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Workstation Status"));
            assert_health(&runtime, "Health · Backend offline");
            let elements = runtime.elements();
            let status = elements
                .iter()
                .find(|element| element.key.as_deref() == Some("workstation-status-content"))
                .expect("Workstation Status region");
            let status_path = format!("{}/", status.path);
            for key in [
                "workstation-health-card",
                "workstation-active-work",
                "workstation-activity",
            ] {
                assert!(
                    elements.iter().any(|element| {
                        element.key.as_deref() == Some(key)
                            && element.path.starts_with(&status_path)
                    }),
                    "{key} must be in the main Status display"
                );
            }
            assert!(!elements
                .iter()
                .filter_map(|element| element.text.as_deref())
                .any(|text| {
                    text.eq_ignore_ascii_case("Workstation Status")
                        || text == "Embedded · Connected"
                }));
            assert!(runtime.find(super::WORKSTATION_FOLDER_TOGGLE).is_some());
            assert!(runtime.find(super::WORKSTATION_CONNECTION_TOGGLE).is_none());
            assert!(runtime.find("backend-readiness-checks").is_none());
            assert!(runtime.find("gateway-backend-card").is_none());
            assert!(runtime.find("workstation-services").is_none());
            assert!(runtime.find("workstation-jobs-counts").is_none());
            assert!(runtime.find("readiness-status-table").is_none());
            assert!(!tree.contains("Workstation activity: registration required"));
            assert!(!tree.contains("Permitted shared backend reads"));
            for key in [
                "gateway-origin",
                "workstation-diagnostics-toggle",
                "gateway-token-file",
                "disconnect",
                "registration-ensure",
                "workspace-create",
                "refresh-checks",
                "dataset-upload",
                "sidebar-context-footer",
                "workstation-setup-gateway",
                "workstation-overview",
                "nav-seed",
            ] {
                assert!(runtime.find(key).is_none(), "retired status control {key}");
            }
            assert!(runtime.find("nav-workstation").is_some());
            assert!(runtime.find("nav-setup").is_some());
            assert!(
                runtime.state.intents.is_empty(),
                "rendering status cannot submit work"
            );

            let mut stale_page = crate::State::fixture();
            stale_page.page = Page::Brain;
            let mut guarded = Runtime::new(
                stale_page,
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            guarded.frame(0.0);
            let guarded_tree = guarded.accessibility_json().to_string();
            assert!(guarded_tree.contains("Workstation Status"));
            assert!(guarded.find("nav-brain").is_none());

            let mut connected = Runtime::new(
                crate::tests::registered_fixture(),
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            connected.frame(0.0);
            assert!(connected
                .accessibility_json()
                .to_string()
                .contains("Workstation Status"));
            assert_health(&connected, "Health · Health unchecked");
            assert!(connected.find("workstation-status-header").is_none());
            assert!(connected.find("workstation-registration-id").is_none());
            assert!(connected.find("workstation-health").is_none());
            assert!(connected.find("workstation-services").is_none());
            assert!(connected.find("workstation-jobs-counts").is_none());
            assert!(connected.find("host-resources-card").is_none());
            assert!(connected.find("toolbar-telemetry").is_some());

            connected.update(|state, _| state.navigate(Page::Brain));
            connected.frame(1.0 / 60.0);
            assert!(connected.find(super::WORKSTATION_FOLDER_TOGGLE).is_none());
            let elements = connected.elements();
            let home = elements
                .iter()
                .find(|element| element.key.as_deref() == Some("nav-workstation"))
                .expect("brand Home button");
            assert_eq!(home.role, "button");
            assert_eq!(home.label.as_deref(), Some("Home"));
            let logo_path = format!("{}/startup-rail-mark-slot", home.path);
            assert!(elements.iter().any(|element| element.path == logo_path));
            assert!(connected.find("sidebar-workstation-heading").is_none());
            connected.update(|_, tx| tx.focus("nav-workstation", true));
            connected.frame(2.0 / 60.0);
            connected.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            connected.frame(3.0 / 60.0);
            assert_eq!(connected.state.page, Page::Workstation);
            let mut clock = 3.0 / 60.0;
            assert!(connected.find("gateway-backend-card").is_none());
            click_within(
                &mut connected,
                "open-workstation-settings",
                size,
                &mut clock,
            );
            assert!(connected.find("gateway-backend-card").is_some());
            assert!(connected.find("status-checks-toggle/trigger").is_some());
            assert!(connected.find("workstation-runtime-card").is_none());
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
        assert!(glass.iter().all(|(_, alpha)| *alpha > 0.0 && *alpha < 0.25));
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
            if reduced_motion {
                let mut clock = 3.0 / 60.0;
                let size = (640.0, 480.0);
                let connect_key = super::WORKSTATION_CONNECTION_TOGGLE;
                assert!(runtime.find(super::CONNECT_CHEVRON).is_none());
                let collapsed_connect = runtime.presented(connect_key).expect("Connect avatar").0;
                click_within(&mut runtime, connect_key, size, &mut clock);
                let elements = runtime.elements();
                let element = |key: &str| {
                    elements
                        .iter()
                        .find(|item| item.key.as_deref() == Some(key))
                        .unwrap_or_else(|| panic!("expected expanded Connect control {key}"))
                };
                let seed = element(super::CONNECT_SEED_ACTORS);
                assert_eq!(seed.label.as_deref(), Some("Seed actors"));
                assert_eq!(seed.visible, seed.rect);
                let chevron = element(super::CONNECT_CHEVRON);
                let power = element(super::CONNECT_EMBEDDED);
                let connect = element(connect_key);
                let center_x = |rect: [f32; 4]| rect[0] + rect[2] * 0.5;
                assert_eq!(
                    (seed.rect[2], seed.rect[3], seed.radius),
                    (44.0, 44.0, 22.0)
                );
                assert!((center_x(seed.rect) - center_x(connect.rect)).abs() < 0.5);
                assert_eq!(connect.rect, collapsed_connect);
                assert_eq!(chevron.visible, chevron.rect);
                assert!((center_x(chevron.rect) - center_x(connect.rect)).abs() < 0.5);
                assert!((center_x(chevron.rect) - center_x(power.rect)).abs() < 0.5);
                assert!(power.rect[1] + power.rect[3] <= chevron.rect[1]);
                assert!(chevron.rect[1] + chevron.rect[3] <= connect.rect[1]);
                assert!(!chevron.focusable);
                assert!(!runtime
                    .accessibility_json()
                    .to_string()
                    .contains(super::CONNECT_CHEVRON));
                click_within(&mut runtime, connect_key, size, &mut clock);
                assert!(runtime.find(super::CONNECT_CHEVRON).is_none());
                click_within(&mut runtime, connect_key, size, &mut clock);
                click_within(&mut runtime, super::CONNECT_SEED_ACTORS, size, &mut clock);
            } else {
                runtime.key(KeyEvent {
                    key: Key::Text(" ".into()),
                    mods: Mods::default(),
                });
                runtime.frame(4.0 / 60.0);
            }
            assert_eq!(runtime.state.page, Page::Brain);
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
            let mut clock = 0.0;
            rt.frame(clock);
            clock += 1.0 / 60.0;
            rt.frame(clock);

            if size.0 < 820.0 {
                assert!(
                    rt.find("compact-icon-rail").is_some(),
                    "640x480 must collapse sidebar into compact-icon-rail"
                );
            } else {
                assert!(rt.find("compact-icon-rail").is_none());
            }
            assert!(rt.find("nav-workstation").is_some());
            assert!(rt.find("nav-jobs").is_some());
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
            assert!(rt.find("backend-mode").is_some());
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
