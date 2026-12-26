//! Allowlisted backend operation cards and workstation-scoped activity.

use chrono::DateTime;
use chrono::Local;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::progress_percentage;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::MaintenanceOperation;
use rune::Cx;
use rune::El;
use rune::Key;
use rune::ScrollSpec;
use rune::TextEdit;
use rune::Tx;
use rune_kit::Cell;
use rune_kit::Kit;
use rune_kit::Progress;
use rune_kit::RollingText;
use rune_kit::SegmentedControl;
use rune_kit::Table;
use rune_kit::TableColumn;
use rune_kit::TextInput;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::SeedStage;
use crate::app::State;
use crate::backend::ModelDefaults;
use crate::backend::ReadRequest;
use crate::backend::ToolCredentialMetadata;
use crate::backend::ToolDefinition;
use crate::configuration::ConfigurationAction;
use crate::icons;
use crate::job_actions::JobAction;
use crate::job_actions::JobActionConfirmation;
use crate::logs::LogStatus;
use crate::maintenance;
use crate::material;
use crate::material::MetalFinish;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;
use crate::views::scroll;
use crate::workspace_navigation::WorkspaceRoute;

const TOOL_TILE_WIDTH: f32 = 168.0;
const VAULT_TILE_WIDTH: f32 = 138.0;
const ROLE_TILE_WIDTH: f32 = 168.0;
const AVATAR_DESCRIPTION_LIMIT: usize = 96;
const JOB_COLUMNS_MIN_WIDTH: f32 = 700.0;
const JOB_APP_WIDTH: f32 = 122.0;
const JOB_STATE_WIDTH: f32 = 172.0;
const JOB_DETAILS_WIDTH: f32 = 62.0;

fn card(state: &State, preferences: ViewPreferences, tone: StatusTone, body: El) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let shadow_ref = (!preferences.matte()).then_some(&state.shadow_offset);
    material::luminous_card(
        body.padding(12.0).gap(8.0).w_full(),
        tone,
        false,
        preferences,
        pointer_ref,
        shadow_ref,
    )
}

fn load_view<T>(
    load: &Load<T>,
    empty: &str,
    placeholder: impl FnOnce() -> El,
    kit: &Kit,
) -> Option<El> {
    match load {
        Load::Idle if !empty.is_empty() => Some(quiet(empty.to_owned(), kit)),
        Load::Pending | Load::Loading => Some(placeholder().role("status")),
        Load::Failed(error) => Some(line(error.clone(), kit).role("alert")),
        Load::Idle | Load::Ready(_) => None,
    }
}

fn catalog_read_error<T>(
    state: &State,
    load: &Load<T>,
    request: ReadRequest,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let kind = request.kind();
    let (title, detail) = match load {
        Load::Failed(error) => ("Could not load data", error.clone()),
        Load::Ready(_) => (
            "Showing last loaded results",
            format!("Refresh failed. {}", state.backend.refresh_error(kind)?),
        ),
        _ => return None,
    };
    let retry = ActionButton::new("Retry")
        .key("catalog-retry")
        .finish(MetalFinish::Gunmetal)
        .busy(state.backend.in_flight(kind))
        .disabled(!state.permission(Permission::ReadBackend))
        .on_press(move |state: &mut State| {
            if !state.backend.in_flight(kind) {
                state.backend_read(request.clone());
            }
        })
        .build(
            kit,
            preferences,
            (!preferences.matte()).then_some(&state.pointer_offset),
        );
    Some(
        rune::col()
            .key("catalog-read-recovery")
            .w_full()
            .gap(8.0)
            .child(
                ui_components::async_status_strip(
                    "catalog-read-error",
                    title,
                    detail,
                    false,
                    StatusTone::Warn,
                    preferences,
                    kit,
                )
                .role("alert"),
            )
            .child(rune::row().child(retry)),
    )
}

fn catalog_load_view<T>(
    state: &State,
    load: &Load<T>,
    request: ReadRequest,
    empty: &str,
    placeholder: impl FnOnce() -> El,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    catalog_read_error(state, load, request, preferences, kit)
        .or_else(|| load_view(load, empty, placeholder, kit))
}

fn receipt_placeholder(key: &str, label: &str, preferences: ViewPreferences) -> El {
    rune::col()
        .key(key.to_owned())
        .w_full()
        .gap(7.0)
        .py(3.0)
        .label(label.to_owned())
        .child(material::skeleton_block(
            Some(0.42),
            None,
            12.0,
            4.0,
            StatusTone::Info,
            preferences,
        ))
        .child(material::skeleton_block(
            Some(0.62),
            None,
            10.0,
            4.0,
            StatusTone::Info,
            preferences,
        ))
}

fn state_tone(value: &str) -> StatusTone {
    let lower = value.to_ascii_lowercase();
    if lower.contains("succeed") || lower.contains("ready") || lower.contains("done") {
        StatusTone::Ok
    } else if lower.contains("run") || lower.contains("pend") || lower.contains("queue") {
        StatusTone::Info
    } else if lower == "paused" {
        StatusTone::Warn
    } else if lower.contains("fail") || lower.contains("err") {
        StatusTone::Err
    } else {
        StatusTone::Neutral
    }
}

fn job_state_label(state: &str) -> &str {
    if state == "paused" {
        "Paused"
    } else {
        state
    }
}

fn job_activity_label(job: &crate::backend::ActivityJob) -> &str {
    if let Some(wait) = job.resource_wait() {
        wait.label()
    } else if job.resource_draining() {
        "Draining"
    } else {
        job_state_label(&job.state)
    }
}

fn job_worker_sync_summary(job: &crate::backend::ActivityJob) -> String {
    let mut parts = Vec::new();
    if !job.state.is_empty() {
        parts.push(job_activity_label(job).to_owned());
    }
    if !job.phase.is_empty() && !job.phase.eq_ignore_ascii_case(&job.state) {
        parts.push(job.visible_phase().to_owned());
    }
    let progress = match (job.progress_done, job.progress_total) {
        (Some(done), Some(total)) if total > 0 => Some(format!("{done} / {total}")),
        (Some(done), _) => Some(format!("{done}")),
        _ => None,
    };
    let mut summary = parts.join(" · ");
    if let Some(progress) = progress {
        if summary.is_empty() {
            summary = progress;
        } else {
            summary.push_str(&format!(" ({progress})"));
        }
    }
    summary
}

fn job_error_summary(job: &crate::backend::ActivityJob) -> &str {
    if job.operation != fleetworks_contracts::ATLAS_CYCLE_OPERATION {
        return &job.error_summary;
    }
    match job.error_summary.as_str() {
        "atlas_gnews_key_missing" => "GNews API key missing. Save a key in Vault.",
        "atlas_newsdata_key_missing" => "NewsData.io API key missing. Save a key in Vault.",
        "atlas_newsapi_key_missing" => "NewsAPI API key missing. Save a key in Vault.",
        "atlas_currents_key_missing" => "Currents API key missing. Save a key in Vault.",
        "atlas_classifier_unavailable" | "atlas_classifier_service_unavailable" => {
            "Rust-BERT worker unavailable. Check the Distributed gateway."
        }
        "atlas_classifier_model_not_configured" => "Rust-BERT checkpoint is not configured.",
        "atlas_classifier_timeout" => "Rust-BERT worker timed out.",
        "atlas_classifier_busy" => "Rust-BERT worker is busy.",
        _ => &job.error_summary,
    }
}

pub(crate) fn page(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    layers: &mut Vec<El>,
    log_width: f32,
) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    match state.page {
        Page::Seed => scroll(maintenance(state, preferences, kit, layers), "seed-body"),
        Page::Tools => tools(state, preferences, kit),
        Page::Vault => vault(state, preferences, kit, layers),
        Page::Models => models(state, preferences, kit, layers),
        Page::Jobs => jobs(state, preferences, kit, log_width),
        _ => rune::col(),
    }
}

fn reset_tool_key_editor(state: &mut State) {
    state.configuration.tool_provider.replace_text("");
    state.clear_tool_credential_draft();
    state.configuration_edited();
    if !matches!(state.configuration.result, Load::Loading) {
        state.configuration.result = Load::Idle;
        state.configuration.message = None;
    }
}

fn open_tool_credential_editor(state: &mut State, provider: &str) {
    if state.page != Page::Vault || !state.permission(Permission::ManageConfiguration) {
        return;
    }
    reset_tool_key_editor(state);
    state.configuration.tool_provider = TextEdit::new(provider);
    state.tool_key_dialog = true;
}

fn system_intro(state: &State, title: &str, detail: &str, kit: &Kit) -> El {
    let route = state.workspace_route();
    let active = WorkspaceRoute::SYSTEM
        .iter()
        .position(|item| *item == route);
    let mut tabs = kit.clone();
    tabs.c.bg_base = theme::hex("#2d3e61");
    rune::col()
        .key("system-resource-intro")
        .w_full()
        .gap(8.0)
        .child(crate::views::task_heading(title, kit))
        .child(quiet(detail, kit).wrap())
        .child(
            SegmentedControl::new(&["Tools", "Models", "Vault"], active)
                .fit()
                .label("System resources")
                .on_pick(|state: &mut State, index, tx| {
                    if let Some(&next) = WorkspaceRoute::SYSTEM.get(index) {
                        if state.workspace_route() != next {
                            state.open_workspace_route(next, tx);
                        }
                    }
                })
                .build(&tabs)
                .self_start()
                .key("system-resource-tabs"),
        )
}

fn tools(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let search = TextInput::new(&state.tool_search)
        .label("Search tools")
        .placeholder("Search tools")
        .width(None)
        .on_edit(|state: &mut State| &mut state.tool_search)
        .build(kit)
        .key("tool-search");
    let mut landing = rune::col()
        .w_full()
        .gap(10.0)
        .child(system_intro(
            state,
            "Tools catalog",
            "Backend-wide · Advertised tool integrations",
            kit,
        ))
        .child(rune::col().key("tool-search-bar").w_full().child(search));
    if let Some(message) = catalog_load_view(
        state,
        &state.backend.tools,
        ReadRequest::Tools,
        "Tool availability has not been observed.",
        || {
            ui_components::skeleton_catalog_avatars(
                "tools-loading",
                "Loading tools",
                TOOL_TILE_WIDTH,
                preferences,
            )
        },
        preferences,
        kit,
    ) {
        landing = landing.child(message);
    }
    if let Load::Ready(catalog) = &state.backend.tools {
        let query = state.tool_search.text.trim().to_lowercase();
        let mut tools = catalog
            .tools
            .iter()
            .filter(|tool| {
                query.is_empty()
                    || [&tool.name, &tool.description, &tool.category, &tool.id]
                        .iter()
                        .any(|field| field.to_lowercase().contains(&query))
            })
            .peekable();
        let catalog = if tools.peek().is_some() {
            rune::col()
                .w_full()
                .gap(8.0)
                .key("tool-box-grid")
                .label("Tool catalog")
                .children(tools.map(|tool| tool_card(state, tool, preferences, kit)))
        } else if catalog.tools.is_empty() {
            quiet("No tools are advertised by this gateway.", kit)
        } else {
            quiet("No tools match your search.", kit).role("status")
        };
        landing = landing.child(catalog);
    }
    scroll(landing, "tools-body")
}

fn avatar_description_preview(description: &str) -> String {
    let description = description.trim();
    if description
        .chars()
        .take(AVATAR_DESCRIPTION_LIMIT + 1)
        .count()
        <= AVATAR_DESCRIPTION_LIMIT
    {
        return description.to_owned();
    }
    let prefix: String = description
        .chars()
        .take(AVATAR_DESCRIPTION_LIMIT - 3)
        .collect();
    format!("{}...", prefix.trim_end())
}

fn tool_card(state: &State, tool: &ToolDefinition, preferences: ViewPreferences, kit: &Kit) -> El {
    let expanded = state.backend.tool_disclosure.as_deref() == Some(tool.id.as_str());
    let id = tool.id.clone();
    let details = rune::col()
        .gap(5.0)
        .child(line(&tool.description, kit).wrap_anywhere())
        .children(
            (!tool.restrictions.is_empty()).then(|| quiet(&tool.restrictions, kit).wrap_anywhere()),
        )
        .children(
            (tool.timeout_seconds > 0)
                .then(|| quiet(format!("Timeout · {} seconds", tool.timeout_seconds), kit)),
        );
    material::glass_panel(
        rune::col()
            .key(format!("tool-{}", tool.id))
            .role("group")
            .label(tool.name.clone())
            .description(tool.restrictions.clone())
            .gap(4.0)
            .w_full()
            .padding(14.0)
            .radius(8.0)
            .child(
                rune::row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(
                        rune::icon(&icons::TOOLS, 19.0)
                            .color(StatusTone::Accent.fg())
                            .a11y_hidden(),
                    )
                    .child(
                        rune::col()
                            .grow(1.0)
                            .min_w(144.0)
                            .gap(4.0)
                            .child(
                                heading(&tool.name, kit)
                                    .key(format!("tool-{}-name", tool.id))
                                    .min_w(0.0)
                                    .wrap_anywhere(),
                            )
                            .child(
                                ui_components::status_pill(
                                    "Advertised",
                                    None,
                                    StatusTone::Neutral,
                                    kit,
                                )
                                .self_start(),
                            )
                            .child(
                                quiet(avatar_description_preview(&tool.description), kit)
                                    .key(format!("tool-{}-description", tool.id))
                                    .wrap_anywhere(),
                            ),
                    )
                    .child(
                        ActionButton::new("Configure & limits")
                            .key(format!("tool-{}-configure", tool.id))
                            .on_press(move |state: &mut State| {
                                state.backend.tool_disclosure = (!expanded).then(|| id.clone());
                            })
                            .build(kit, preferences, None)
                            .expanded(expanded)
                            .description(format!("Configuration and limits for {}", tool.name)),
                    ),
            )
            .children(expanded.then_some(details)),
        preferences,
    )
}

fn vault(state: &State, preferences: ViewPreferences, kit: &Kit, layers: &mut Vec<El>) -> El {
    let search = TextInput::new(&state.vault_search)
        .label("Search provider keys")
        .placeholder("Search provider keys")
        .width(None)
        .on_edit(|state: &mut State| &mut state.vault_search)
        .build(kit)
        .key("vault-search");
    let mut landing = rune::col()
        .w_full()
        .gap(10.0)
        .child(system_intro(
            state,
            "Vault",
            "Backend-wide · Provider keys and access",
            kit,
        ))
        .child(rune::col().key("vault-search-bar").w_full().child(search));
    if !state.tool_key_dialog {
        landing = landing.children(catalog_load_view(
            state,
            &state.backend.profile,
            ReadRequest::Profile,
            "Credential availability has not been observed.",
            || {
                ui_components::skeleton_catalog_avatars(
                    "tool-credentials-loading",
                    "Loading provider credentials",
                    VAULT_TILE_WIDTH,
                    preferences,
                )
            },
            preferences,
            kit,
        ));
    }
    if let Load::Ready(profile) = &state.backend.profile {
        landing = landing.child(
            quiet("Backend-managed provider keys · protected scope", kit)
                .key("vault-protected-scope")
                .role("status"),
        );
        let query = state.vault_search.text.trim().to_lowercase();
        let mut credentials = profile
            .tool_credentials
            .iter()
            .filter(|credential| {
                query.is_empty() || credential.provider.to_lowercase().contains(&query)
            })
            .peekable();
        let can_configure = state.permission(Permission::ManageConfiguration);
        let grid = if credentials.peek().is_some() {
            rune::col()
                .w_full()
                .gap(6.0)
                .key("vault-grid")
                .label("Provider keys")
                .children(
                    credentials
                        .map(|credential| provider_key_avatar(credential, can_configure, kit)),
                )
        } else if profile.tool_credentials.is_empty() {
            quiet("No provider key slots are advertised by this gateway.", kit)
        } else {
            quiet("No provider keys match your search.", kit).role("status")
        };
        landing = landing.child(grid);
    }
    tool_key_dialog(state, preferences, kit, layers);
    scroll(landing, "vault-body")
}

fn provider_key_avatar(credential: &ToolCredentialMetadata, can_configure: bool, kit: &Kit) -> El {
    let provider = &credential.provider;
    let primary = if credential.primary_present {
        "Primary configured"
    } else {
        "Primary empty"
    };
    let fallback = if credential.fallback_present {
        "Fallback configured"
    } else {
        "Fallback empty"
    };
    let tone = if credential.primary_present || credential.fallback_present {
        StatusTone::Ok
    } else {
        StatusTone::Neutral
    };
    let tile = rune::row()
        .w_full()
        .padding(10.0)
        .gap(10.0)
        .radius(8.0)
        .fill(kit.c.surface_base)
        .center_y()
        .flex_wrap()
        .key(format!("tool-key-open-{provider}"))
        .role("button")
        .label(format!("Configure API keys for {provider}"))
        .description(format!("{primary}. {fallback}."))
        .disabled(!can_configure)
        .child(rune::icon(&icons::KEY, 16.0).color(tone.fg()).a11y_hidden())
        .child(
            heading(provider, kit)
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere()
                .a11y_hidden(),
        )
        .child(quiet(primary, kit).a11y_hidden())
        .child(quiet(fallback, kit).a11y_hidden());
    if can_configure {
        let provider = provider.clone();
        tile.focusable(true)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .hover(kit.c.layer_02)
            .on_press(move |state: &mut State| open_tool_credential_editor(state, &provider))
    } else {
        tile
    }
}

fn tool_key_dialog(state: &State, preferences: ViewPreferences, kit: &Kit, layers: &mut Vec<El>) {
    if !state.tool_key_dialog {
        return;
    }
    let provider = &state.configuration.tool_provider.text;
    let title = format!("{provider} API keys");
    layers.extend(ui_components::glass_dialog(
        "tool-api-key",
        &title,
        480.0,
        rune::col()
            .key("provider-key-editor")
            .w_full()
            .max_h(384.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .padding(16.0)
            .gap(12.0)
            .children(catalog_read_error(
                state,
                &state.backend.profile,
                ReadRequest::Profile,
                preferences,
                kit,
            ))
            .child(tool_key_editor(state, preferences, kit))
            .child(configuration_status(
                state,
                ConfigurationAction::ToolCredentials,
                preferences,
                kit,
            )),
        false,
        |state: &mut State, _tx| {
            state.tool_key_dialog = false;
            reset_tool_key_editor(state);
        },
        preferences,
        kit,
    ));
}

fn tool_key_editor(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    rune::col().gap(12.0).child(quiet(
                "Keys remain masked and are sent only after confirmation. Blank fields preserve saved keys; clearing a slot requires its explicit toggle.",
                kit,
            ))
            .child(input(
                "Primary API key",
                &state.configuration.tool_primary,
                |state| &mut state.configuration.tool_primary,
                true,
                "tool-key-primary",
                kit,
            ))
            .child(input(
                "Fallback API key",
                &state.configuration.tool_fallback,
                |state| &mut state.configuration.tool_fallback,
                true,
                "tool-key-fallback",
                kit,
            ))
            .child(ui_components::inline_toggle_row(
                "tool-key-clear-primary",
                state.configuration.clear_tool_primary,
                "Clear primary key…",
                Some("When enabled, confirming removes the saved primary slot"),
                false,
                kit,
                |state: &mut State| {
                    state.configuration.clear_tool_primary =
                        !state.configuration.clear_tool_primary;
                    state.configuration.tool_primary.replace_text("");
                    state.configuration_edited();
                },
            ))
            .child(ui_components::inline_toggle_row(
                "tool-key-clear-fallback",
                state.configuration.clear_tool_fallback,
                "Clear fallback key…",
                Some("When enabled, confirming removes the saved fallback slot"),
                false,
                kit,
                |state: &mut State| {
                    state.configuration.clear_tool_fallback =
                        !state.configuration.clear_tool_fallback;
                    state.configuration.tool_fallback.replace_text("");
                    state.configuration_edited();
                },
            ))
            .child(
                ActionButton::new("Review key replacement")
                    .key("tool-credentials-preview")
                    .icon(&icons::SHIELD_CHECK)
                    .finish(MetalFinish::GoldCta)
                    .busy(matches!(state.configuration.result, Load::Loading))
                    .disabled(
                        !state.permission(Permission::ManageConfiguration)
                            || !matches!(state.backend.profile, Load::Ready(_)),
                    )
                    .on_press(|state: &mut State| state.preview_tool_credentials())
                    .build(kit, preferences, pointer_ref),
            )
}

fn input(
    label: &str,
    edit: &TextEdit,
    getter: for<'a> fn(&'a mut State) -> &'a mut TextEdit,
    secure: bool,
    key: &str,
    kit: &Kit,
) -> El {
    let field = TextInput::new(edit)
        .label(label.to_owned())
        .width(None)
        .on_edit(getter)
        .on_change(|state: &mut State, _| state.configuration_edited());
    let field = if secure { field.secure() } else { field };
    rune::col()
        .gap(4.0)
        .child(quiet(label.to_owned(), kit))
        .child(field.build(kit).key(key.to_owned()))
}

const ROLE_EDITOR_BACK: &str = "model-role-back";

fn model_role_key(role: &str) -> String {
    format!("model-role-edit-{role}")
}

fn press_on_return(
    state: &mut State,
    event: &rune::KeyEvent,
    tx: &mut Tx,
    press: impl FnOnce(&mut State, &mut Tx),
) -> bool {
    if event.key != Key::Enter || event.mods != rune::Mods::default() {
        return false;
    }
    if !tx.key_repeat() {
        press(state, tx);
    }
    true
}

fn models(state: &State, preferences: ViewPreferences, kit: &Kit, layers: &mut Vec<El>) -> El {
    let role = &state.configuration.role.text;
    let editing = !role.is_empty();
    let header = if editing {
        rune::row()
            .w_full()
            .center_y()
            .gap(12.0)
            .child(
                ActionButton::new("Back to roles")
                    .key(ROLE_EDITOR_BACK)
                    .icon(&icons::CHEVRON_LEFT)
                    .finish(MetalFinish::Gunmetal)
                    .on_press_tx(back_to_roles)
                    .build(
                        kit,
                        preferences,
                        (!preferences.matte()).then_some(&state.pointer_offset),
                    )
                    .on_key(|state: &mut State, event, tx| {
                        press_on_return(state, event, tx, back_to_roles)
                    }),
            )
            .child(
                heading(role.clone(), kit)
                    .role("heading")
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap_anywhere(),
            )
    } else {
        system_intro(
            state,
            "Model roles",
            "Backend-wide · Configure primary and fallback models",
            kit,
        )
    };
    let mut body = rune::col().gap(12.0).child(header);
    if let Some(message) = catalog_load_view(
        state,
        &state.backend.models,
        ReadRequest::Models,
        "Role assignments have not been observed.",
        || {
            ui_components::skeleton_catalog_avatars(
                "models-loading",
                "Loading role assignments",
                ROLE_TILE_WIDTH,
                preferences,
            )
        },
        preferences,
        kit,
    ) {
        body = body.child(message);
    }
    if let Load::Ready(defaults) = &state.backend.models {
        body = body.child(material::glass_panel(
            rune::row()
                .w_full()
                .padding(10.0)
                .center_y()
                .gap(10.0)
                .child(
                    rune::icon(&icons::SHIELD_CHECK, 19.0)
                        .color(StatusTone::Info.fg())
                        .a11y_hidden(),
                )
                .child(
                    rune::col()
                        .gap(3.0)
                        .min_w(0.0)
                        .grow(1.0)
                        .child(
                            heading(
                                format!(
                                    "Configuration revision {}",
                                    defaults.configuration_revision
                                ),
                                kit,
                            )
                            .wrap_anywhere(),
                        )
                        .child(quiet("Role assignments and capabilities", kit).wrap()),
                ),
            preferences,
        ));
        if editing {
            if defaults.roles.contains(role) {
                body = body.child(material::canvas_tile(
                    crate::configuration_views::role_row_editor(state, kit, layers).padding(12.0),
                    true,
                    preferences,
                ));
            } else {
                body = body.child(quiet("This role is no longer available.", kit).role("status"));
            }
        } else if defaults.roles.is_empty() {
            body = body.child(quiet("No roles are advertised by this gateway.", kit));
        } else {
            let can_configure = state.permission(Permission::ManageConfiguration);
            body = body.child(
                rune::col()
                    .w_full()
                    .gap(8.0)
                    .key("model-role-grid")
                    .role("group")
                    .label("Role assignments")
                    .children(defaults.roles.iter().map(|role| {
                        model_role_row(state, role, defaults, can_configure, preferences, kit)
                    })),
            );
        }
    }
    body = body.child(configuration_status(
        state,
        ConfigurationAction::ModelRole,
        preferences,
        kit,
    ));
    if editing {
        scroll(body, "model-role-editor-body").on_key(|state: &mut State, event, tx| {
            if event.key != Key::Escape || state.configuration.model_picker.is_some() {
                return false;
            }
            if !tx.key_repeat() {
                back_to_roles(state, tx);
            }
            true
        })
    } else {
        scroll(body, "models-body")
    }
}

fn model_role_row(
    state: &State,
    role: &str,
    defaults: &ModelDefaults,
    can_configure: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let assignment = defaults.assignment(role);
    let primary = assignment
        .as_ref()
        .map_or_else(|| "Unconfigured".to_owned(), |value| value.primary.label());
    let fallbacks = match assignment.as_ref().map_or(0, |value| value.fallbacks.len()) {
        0 => None,
        1 => Some("1 fallback".to_owned()),
        count => Some(format!("{count} fallbacks")),
    };
    let description = match &fallbacks {
        Some(fallbacks) => format!("{primary}. {fallbacks}."),
        None => primary.clone(),
    };
    let role_name = role.to_owned();
    let open = move |state: &mut State, tx: &mut Tx| {
        if state.page != Page::Models || !state.permission(Permission::ManageConfiguration) {
            return;
        }
        state.edit_model_role(&role_name);
        if state.configuration.role.text == role_name {
            tx.focus(ROLE_EDITOR_BACK, tx.focus_visible());
        }
    };
    let configure = ActionButton::new("Configure")
        .key(model_role_key(role))
        .disabled(!can_configure)
        .on_press_tx(open.clone())
        .build(kit, preferences, None)
        .label(format!("Edit assignment for {role}"))
        .description(description.clone())
        .help(description)
        .on_key(move |state: &mut State, event, tx| press_on_return(state, event, tx, &open));
    let assignment_tone = if assignment.is_some() {
        StatusTone::Ok
    } else {
        StatusTone::Warn
    };
    let expanded = state.backend.role_disclosure.as_deref() == Some(role);
    let mut receipts = rune::col().gap(5.0).child(quiet(
        format!("Configuration revision {}", defaults.configuration_revision),
        kit,
    ));
    if let Some(assignment) = assignment {
        receipts = receipts
            .child(line(format!("Primary · {}", assignment.primary.label()), kit).wrap_anywhere());
        for (index, fallback) in assignment.fallbacks.iter().enumerate() {
            receipts = receipts.child(
                quiet(
                    format!("Fallback {} · {}", index + 1, fallback.label()),
                    kit,
                )
                .wrap_anywhere(),
            );
        }
    }
    let key = format!("model-role-receipts-{role}");
    let disclose_role = role.to_owned();
    let disclosure = ActionButton::new("Capabilities & receipts")
        .key(key)
        .finish(MetalFinish::ObsidianPill)
        .on_press(move |state: &mut State| {
            state.backend.role_disclosure = (!expanded).then(|| disclose_role.clone());
        })
        .build(kit, preferences, None)
        .expanded(expanded)
        .self_start();
    let row = rune::row()
        .w_full()
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .child(
            rune::col()
                .grow(1.0)
                .min_w(135.0)
                .gap(2.0)
                .child(heading(role, kit).wrap_anywhere())
                .child(disclosure),
        )
        .child(ui_components::status_pill(
            avatar_description_preview(&primary),
            None,
            assignment_tone,
            kit,
        ))
        .child(configure);
    material::glass_panel(
        rune::col()
            .w_full()
            .padding(8.0)
            .gap(5.0)
            .child(row)
            .children(expanded.then_some(receipts)),
        preferences,
    )
}

fn back_to_roles(state: &mut State, tx: &mut Tx) {
    let role = state.configuration.role.text.clone();
    state.configuration.role.replace_text("");
    state.configuration.model_picker = None;
    state.configuration_edited();
    if state.permission(Permission::ManageConfiguration)
        && matches!(&state.backend.models, Load::Ready(defaults) if defaults.roles.contains(&role))
    {
        let key = model_role_key(&role);
        tx.scroll_into_view(&key);
        tx.focus(key, tx.focus_visible());
    } else {
        tx.focus(state.shell_focus_anchor(), tx.focus_visible());
    }
}

fn configuration_status(
    state: &State,
    action: ConfigurationAction,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let mut body = rune::col().gap(8.0);
    if let Some(confirmation) = state
        .configuration
        .confirmation
        .as_ref()
        .filter(|confirmation| confirmation.change.action() == action)
    {
        body = body
            .key("configuration-confirmation")
            .padding(12.0)
            .radius(8.0)
            .fill(theme::hex(theme::SELECTION_SURFACE))
            .border(1.0, theme::hex(theme::ACCENT))
            .child(heading("Confirm configuration update", kit))
            .child(quiet(confirmation.change.summary(), kit))
            .child(
                rune::row()
                    .gap(8.0)
                    .child(
                        ActionButton::new("Confirm change")
                            .key("configuration-confirm")
                            .icon(&icons::SHIELD_CHECK)
                            .finish(MetalFinish::FracturedConfirm)
                            .on_press(|state: &mut State| state.confirm_configuration())
                            .build(kit, preferences, pointer_ref),
                    )
                    .child(
                        ActionButton::new("Keep current configuration")
                            .key("configuration-cancel")
                            .finish(MetalFinish::Gunmetal)
                            .on_press(|state: &mut State| state.configuration.confirmation = None)
                            .build(kit, preferences, pointer_ref),
                    ),
            );
    }
    if let Some(message) = load_view(
        &state.configuration.result,
        "",
        || {
            receipt_placeholder(
                "configuration-receipt-loading",
                "Saving configuration",
                preferences,
            )
        },
        kit,
    ) {
        body = body.child(message);
    }
    if let Load::Ready(saved) = &state.configuration.result {
        body = body.child(
            ui_components::async_status_strip(
                "config-saved",
                "Configuration saved",
                format!("Revision {}", saved.configuration_revision),
                false,
                StatusTone::Ok,
                preferences,
                kit,
            )
            .role("status"),
        );
    }
    if let Some(message) = &state.configuration.message {
        body = body.child(line(message.clone(), kit).role("status"));
    }
    body
}

fn truncate_id(value: &str, max_chars: usize) -> String {
    let total = value.chars().count();
    if total <= max_chars || max_chars < 6 {
        return value.to_owned();
    }
    let keep = (max_chars - 1) / 2;
    let tail_keep = max_chars - 1 - keep;
    let head: String = value.chars().take(keep).collect();
    let tail: String = value.chars().skip(total - tail_keep).collect();
    format!("{head}…{tail}")
}

fn jobs(state: &State, preferences: ViewPreferences, kit: &Kit, log_width: f32) -> El {
    let show_detail = state.registration.context.is_some() && state.backend.selected_job.is_some();
    let (key, offset, pane) = if show_detail {
        (
            "jobs-detail-view",
            48.0,
            job_logs(state, preferences, kit, log_width),
        )
    } else {
        (
            "jobs-list-view",
            -48.0,
            jobs_list(state, preferences, kit, log_width >= JOB_COLUMNS_MIN_WIDTH),
        )
    };
    // Destination navigation supplies the entrance when Jobs first opens.
    let transition = if state.backend.animate_jobs_pane {
        let mut transition = crate::app::surface_transition(
            preferences.reduced_motion,
            rune::Transition::offset(offset, 0.0),
        );
        transition.springs.exit = rune::Spring::NONE;
        transition
    } else {
        rune::Transition::none()
    };
    rune::col()
        .key("jobs-view")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .child(
            rune::col()
                .key(key)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .transition(transition)
                .child(pane),
        )
}

fn loaded_status_button(
    group: Option<&'static str>,
    count: usize,
    selected: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let label = group.unwrap_or("All");
    let action = ActionButton::new(format!("{label}  {count}"))
        .key(format!("jobs-loaded-{}", label.to_ascii_lowercase()))
        .finish(if selected {
            MetalFinish::Gunmetal
        } else {
            MetalFinish::ObsidianPill
        })
        .on_press(move |state: &mut State| state.backend.jobs_filter.group = group);
    action
        .build(kit, preferences, None)
        .grow(1.0)
        .min_w(96.0)
        .h(34.0)
        .checked(selected)
        .label(format!(
            "{label}, {count} loaded{}",
            if selected { ", selected" } else { "" }
        ))
}

fn jobs_list(state: &State, preferences: ViewPreferences, kit: &Kit, columns: bool) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let header_count = match (&state.scoped_jobs.page, state.scoped_jobs.status) {
        (Some(page), crate::jobs_query::JobsLoad::Ready) => {
            if let Some(total) = page.matched_total {
                Some((total, format!("{} in scope", count_label(total, "job"))))
            } else {
                let loaded = state.scoped_jobs.row_count() as u64;
                Some((loaded, format!("{loaded} loaded")))
            }
        }
        _ => match &state.backend.jobs {
            Load::Ready(jobs) => {
                let loaded = jobs.rows.len() as u64;
                Some((loaded, count_label(loaded, "loaded job")))
            }
            _ => None,
        },
    };
    let jobs_unsynced = (state.scoped_jobs.status == crate::jobs_query::JobsLoad::Ready)
        .then_some(state.scoped_jobs.message.as_ref())
        .flatten()
        .map(|error| {
            crate::views::unsynced_glyph(
                "jobs-unsynced",
                format!("Jobs list unsynced · {error}"),
                kit,
            )
        });
    let count_pill = if header_count.is_some() || jobs_unsynced.is_some() {
        let mut slot = rune::row().gap(6.0).center_y();
        if let Some((n, label)) = header_count {
            slot = slot.child(
                RollingText::new("jobs-total-count", label)
                    .value(n as f64)
                    .font(kit.ty.small_medium)
                    .color(theme::hex(theme::ACCENT_HOVER))
                    .build(kit),
            );
        }
        if let Some(glyph) = jobs_unsynced {
            slot = slot.child(glyph);
        }
        Some(slot)
    } else {
        None
    };
    let mut body = rune::col().gap(8.0).child(
        rune::col()
            .gap(5.0)
            .child(crate::views::task_heading("Jobs", kit))
            .child(
                rune::row()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(quiet("Workstation activity", kit))
                    .children(count_pill),
            ),
    );
    let Some(context) = &state.registration.context else {
        return scroll(
            body.child(ui_components::async_status_strip(
                "jobs-unregistered",
                "Workstation registration required",
                "Workstation registration is required to read activity. No global jobs or logs are displayed.",
                false,
                StatusTone::Warn,
                preferences,
                kit,
            )),
            "jobs-body",
        );
    };
    if !state.permission(Permission::ReadWorkstationActivity) {
        return scroll(
            body.child(ui_components::async_status_strip(
                "jobs-permission-required",
                "Activity access required",
                "Ask your operator for permission to view this workstation’s activity.",
                false,
                StatusTone::Warn,
                preferences,
                kit,
            )),
            "jobs-body",
        );
    }
    if state.activity_tab == crate::logs::ActivityTab::Logs {
        body = body.child(quiet("Select a job to review its logs.", kit).role("status"));
    }
    if state.job_delete_completed() {
        body = body.child(
            line("Job and logs deleted", kit)
                .key("job-action-receipt")
                .role("status")
                .focusable(true)
                .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT)),
        );
    }
    if let Some(message) = load_view(
        &state.backend.jobs,
        "Workstation activity has not been observed.",
        || ui_components::skeleton_job_list(preferences, kit),
        kit,
    ) {
        body = body.child(message);
    }
    if state.scoped_jobs.can_restart() {
        body = body.child(
            ActionButton::new("Reload Jobs")
                .key("jobs-restart")
                .icon(&icons::REFRESH)
                .finish(MetalFinish::ObsidianPill)
                .on_press(|state: &mut State| {
                    if state.scoped_jobs.can_restart() {
                        state.request_jobs(crate::jobs_query::JobsEvent::Apply);
                    }
                })
                .build(kit, preferences, pointer_ref),
        );
    }
    if state.scoped_jobs.can_retry_head() {
        body = body.child(
            ActionButton::new("Retry")
                .key("jobs-head-retry")
                .icon(&icons::REFRESH)
                .finish(MetalFinish::ObsidianPill)
                .disabled(state.scoped_jobs.busy())
                .on_press(|state: &mut State| {
                    if state.scoped_jobs.can_retry_head() && !state.scoped_jobs.busy() {
                        state.request_jobs(crate::jobs_query::JobsEvent::Poll);
                    }
                })
                .build(kit, preferences, pointer_ref),
        );
    }
    if state
        .scoped_jobs
        .access_rejected(context, state.connection.epoch, state.origin_revision())
    {
        body = body.child(
            ActionButton::new("Open Workstation")
                .key("jobs-access-workstation")
                .finish(MetalFinish::ObsidianPill)
                .on_press_tx(|state: &mut State, tx| {
                    state.navigate_destination(Page::Workstation, tx);
                    tx.focus("workspace-areas", tx.focus_visible());
                })
                .build(kit, preferences, pointer_ref),
        );
    }
    if let Load::Ready(jobs) = &state.backend.jobs {
        if jobs.rows.is_empty() {
            body = body.child(crate::views::empty_workspace(
                &crate::icons::JOBS,
                "No jobs are associated with this workstation.",
                "Jobs appear here when you start an import or analysis.",
                kit,
            ));
        } else {
            let mut groups = [
                ("Running", Vec::new()),
                ("Queued", Vec::new()),
                ("Paused", Vec::new()),
                ("Failed", Vec::new()),
                ("Completed", Vec::new()),
                ("Other", Vec::new()),
            ];
            let filter = &state.backend.jobs_filter;
            let query = filter.search.text.trim().to_lowercase();
            for job in &jobs.rows {
                // Only search values already visible on the collapsed row.
                if !query.is_empty()
                    && !job.display_name().to_lowercase().contains(&query)
                    && !job.app.to_lowercase().contains(&query)
                {
                    continue;
                }
                let group = match job.state.as_str() {
                    "running" => 0,
                    "queued" | "retry_scheduled" => 1,
                    "paused" => 2,
                    "failed" => 3,
                    "completed" => 4,
                    _ => 5,
                };
                groups[group].1.push(job);
            }
            let search = TextInput::new(&filter.search)
                .label("Search loaded jobs by name or app")
                .placeholder("Search loaded jobs by name or app")
                .leading_icon(kit.glyph.search)
                .width(None)
                .on_edit(|state: &mut State| &mut state.backend.jobs_filter.search)
                .build(kit)
                .key("jobs-loaded-search")
                .w_full();
            let total = groups.iter().map(|(_, rows)| rows.len()).sum();
            let mut statuses = rune::row()
                .key("jobs-status-bar")
                .role("group")
                .label("Loaded jobs by status")
                .w_full()
                .gap(5.0)
                .flex_wrap()
                .child(loaded_status_button(
                    None,
                    total,
                    filter.group.is_none(),
                    preferences,
                    kit,
                ));
            for (label, rows) in &groups {
                let label = *label;
                let selected = filter.group == Some(label);
                if selected || !rows.is_empty() {
                    statuses = statuses.child(loaded_status_button(
                        Some(label),
                        rows.len(),
                        selected,
                        preferences,
                        kit,
                    ));
                }
            }
            body = body
                .child(material::glass_control(search, preferences))
                .child(statuses);
            let mut any_visible = false;
            let mut listing = rune::col().key("jobs-loaded-results").w_full().gap(6.0);
            // Keep every row under the same parent when refreshed jobs move between states.
            for (label, rows) in groups.into_iter().filter(|(label, rows)| {
                !rows.is_empty() && filter.group.is_none_or(|selected| selected == *label)
            }) {
                if columns && !any_visible {
                    listing = listing.child(
                        rune::row()
                            .key("jobs-list-columns")
                            .w_full()
                            .px(8.0)
                            .py(6.0)
                            .gap(8.0)
                            .radius(5.0)
                            .fill(kit.c.layer_02)
                            .child(quiet("Name", kit).grow(1.0).min_w(0.0))
                            .child(quiet("App", kit).w(JOB_APP_WIDTH))
                            .child(quiet("State", kit).w(JOB_STATE_WIDTH))
                            .child(quiet("Details", kit).w(JOB_DETAILS_WIDTH)),
                    );
                }
                any_visible = true;
                if !columns {
                    listing = listing.child(jobs_group_heading(label, rows.len(), kit));
                }
                for job in rows {
                    listing = listing.child(job_row(state, job, preferences, kit, columns));
                }
            }
            if any_visible {
                body = body.child(listing);
            } else {
                body = body.child(quiet("No loaded jobs match these filters.", kit).role("status"));
            }
        }
        body = body.child(jobs_tail(
            state,
            jobs.rows.len(),
            kit,
            preferences,
            pointer_ref,
        ));
    }
    scroll(body, "jobs-body")
}

fn jobs_group_heading(label: &str, count: usize, kit: &Kit) -> El {
    rune::row()
        .key(format!("jobs-group-{}", label.to_ascii_lowercase()))
        .role("heading")
        .label(format!("{label} · {count}"))
        .w_full()
        .px(9.0)
        .py(5.0)
        .radius(5.0)
        .fill(kit.c.layer_02)
        .child(quiet(format!("{label} · {count}"), kit).a11y_hidden())
}

fn activity_job_key(id: &str) -> String {
    format!("activity-job-{id}")
}

pub(crate) fn sync_jobs_row_focus(state: &mut State, tx: &Tx) -> bool {
    let row = if state.page == Page::Jobs && state.backend.selected_job.is_none() {
        tx.focused()
            .and_then(|key| key.strip_prefix("activity-job-"))
    } else {
        None
    };
    if row == state.backend.focused_job_row.as_deref() {
        return false;
    }
    state.backend.focused_job_row = row.map(str::to_owned);
    true
}

fn job_timestamp(label: &str, value: &str) -> Option<String> {
    let at = DateTime::parse_from_rfc3339(value)
        .ok()?
        .with_timezone(&Local);
    Some(format!("{label} {}", at.format("%b %-d, %Y · %-I:%M %p")))
}

fn job_row(
    state: &State,
    job: &crate::backend::ActivityJob,
    preferences: ViewPreferences,
    kit: &Kit,
    columns: bool,
) -> El {
    let id = job.id.clone();
    let hovered_id = id.clone();
    let open_id = id.clone();
    let tone = if job.resource_wait().is_some() || job.resource_draining() {
        StatusTone::Warn
    } else {
        state_tone(&job.state)
    };
    let activity = job_activity_label(job);
    let title = job.display_name();
    let visibility = if job.status_only {
        " · status only"
    } else {
        ""
    };
    let metadata = format!("{} · {}{visibility}", job.app, truncate_id(&job.id, 24));
    let private = job.private_details_available && !job.status_only;
    let expanded = state.backend.focused_job_row.as_deref() == Some(job.id.as_str())
        || state.backend.hovered_job_row.as_deref() == Some(job.id.as_str());
    let phase = job.visible_phase().trim();
    let timeline = if private {
        let at = job_timestamp("Finished", &job.finished_at)
            .or_else(|| job_timestamp("Active since", &job.active_since));
        match (phase.is_empty() || phase.eq_ignore_ascii_case(activity), at) {
            (true, at) => at,
            (false, Some(at)) => Some(format!("{phase} · {at}")),
            (false, None) => Some(phase.to_owned()),
        }
    } else {
        None
    };
    let duration = private
        .then(|| {
            let started = DateTime::parse_from_rfc3339(&job.active_since).ok()?;
            let finished = DateTime::parse_from_rfc3339(&job.finished_at).ok()?;
            let seconds = (finished - started).num_seconds();
            (seconds >= 0).then(|| format!("{}m {:02}s", seconds / 60, seconds % 60))
        })
        .flatten();
    let progress = if private && crate::backend::job_is_active(&job.state) {
        job.progress_done
            .zip(job.progress_total)
            .and_then(|(done, total)| {
                progress_percentage(u64::try_from(done).ok()?, u64::try_from(total).ok()?)
            })
    } else {
        None
    };
    let app = quiet(format!("{}{visibility}", job.app), kit).wrap_anywhere();
    let identity = rune::row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(ui_components::status_dot(tone, preferences))
        .child(
            rune::row()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(
                    rune::text(title.clone())
                        .font(kit.ty.ui_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY))
                        .wrap_anywhere(),
                )
                .children(
                    (!columns).then(|| quiet(format!("{}{visibility}", job.app), kit).wrap()),
                ),
        )
        .children(duration.map(|duration| quiet(duration, kit)))
        .children(progress.map(|percent| {
            rune::row()
                .key(format!("job-progress-{}", job.id))
                .center_y()
                .gap(4.0)
                .role("progressbar")
                .label("Recorded progress")
                .a11y_value(format!("{percent}%"))
                .child(
                    rune::row()
                        .size(36.0, 4.0)
                        .radius(2.0)
                        .fill(kit.c.layer_03)
                        .child(
                            rune::el()
                                .w_frac(f32::from(percent) / 100.0)
                                .h_full()
                                .radius(2.0)
                                .fill(tone.fg()),
                        ),
                )
                .child(quiet(format!("{percent}%"), kit).a11y_hidden())
        }));
    let indicator = ui_components::status_pill(activity, None, tone, kit);
    let details = rune::icon(&icons::CHEVRON_RIGHT, 14.0)
        .color(kit.c.text_muted)
        .a11y_hidden();
    let row = rune::row()
        .w_full()
        .px(8.0)
        .py(8.0)
        .min_h(44.0)
        .gap(8.0)
        .center_y()
        .child(identity);
    let row = if columns {
        row.child(app.w(JOB_APP_WIDTH))
            .child(rune::row().w(JOB_STATE_WIDTH).child(indicator))
            .child(
                rune::row()
                    .w(JOB_DETAILS_WIDTH)
                    .justify_end()
                    .child(details),
            )
    } else {
        row.child(indicator).child(details)
    };
    let mut tile_content = rune::col().w_full().child(row);
    if private && expanded {
        tile_content = tile_content.child(
            rune::col()
                .w_full()
                .gap(5.0)
                .px(8.0)
                .pb(8.0)
                .child(quiet(timeline.unwrap_or(metadata), kit).wrap_anywhere()),
        );
    }
    material::glass_panel(tile_content, preferences)
        .hover(kit.c.hover)
        .key(activity_job_key(&job.id))
        .role("button")
        .label(format!("{title} · {activity}{visibility}"))
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .on_hover_change(move |state: &mut State, hovered, _| {
            if hovered {
                state.backend.hovered_job_row = Some(hovered_id.clone());
            } else if state.backend.hovered_job_row.as_deref() == Some(hovered_id.as_str()) {
                state.backend.hovered_job_row = None;
            }
        })
        .on_press_tx(move |state: &mut State, tx| {
            state.select_job(&id);
            if state.backend.selected_job.as_deref() == Some(id.as_str()) {
                tx.focus("jobs-back-to-list", tx.focus_visible());
            }
        })
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                state.select_job(&open_id);
                if state.backend.selected_job.as_deref() == Some(open_id.as_str()) {
                    tx.focus("jobs-back-to-list", tx.focus_visible());
                }
            }
            true
        })
}

const JOB_RETRY_KEY: &str = "job-retry-preview";
const JOB_RETRY_CONFIRM_KEY: &str = "job-action-confirm";

fn dismiss_actor_seed_retry(state: &mut State, tx: &mut Tx) {
    if matches!(state.job_actions.response, Load::Loading) {
        return;
    }
    state.job_actions.confirmation = None;
    tx.focus(JOB_RETRY_KEY, tx.focus_visible());
}

fn actor_seed_retry_confirmation(
    state: &State,
    confirmation: &JobActionConfirmation,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let pending = matches!(state.job_actions.response, Load::Loading);
    let disabled_reason = (!pending)
        .then(|| state.job_action_disabled_reason(JobAction::Retry))
        .flatten();
    let title = if confirmation.title.is_empty() {
        "Actor seed"
    } else {
        &confirmation.title
    };
    let description = if pending {
        "Preparing the retry…"
    } else {
        disabled_reason
            .as_deref()
            .unwrap_or("The failed task resumes from its saved checkpoint.")
    };
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let confirm = ActionButton::icon_only("Confirm retry", kit.glyph.check)
        .key(JOB_RETRY_CONFIRM_KEY)
        .finish(MetalFinish::FracturedConfirm)
        .busy(pending)
        .disabled(disabled_reason.is_some())
        .on_press(State::confirm_job_action)
        .build(kit, preferences, pointer_ref)
        .help("Confirm retry");
    let cancel = ActionButton::icon_only("Cancel retry", kit.glyph.close)
        .key("job-action-cancel")
        .finish(MetalFinish::Fractured)
        .disabled(pending)
        .on_press_tx(dismiss_actor_seed_retry)
        .build(kit, preferences, pointer_ref)
        .help("Cancel retry");
    rune::row()
        .key("job-action-confirmation")
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            rune::col()
                .key("actor-seed-retry-copy")
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(heading(format!("Confirm retry for {title}"), kit))
                .child(quiet(description, kit)),
        )
        .child(rune::row().gap(8.0).child(confirm).child(cancel))
        .on_key(|state: &mut State, event, tx| {
            if event.key != Key::Escape {
                return false;
            }
            if !tx.key_repeat() {
                dismiss_actor_seed_retry(state, tx);
            }
            true
        })
}

const KEEP_JOB_KEY: &str = "job-action-keep";
const CONFIRM_JOB_ACTION_KEY: &str = "job-action-confirm";

#[derive(Clone, Copy)]
struct LogJobAction {
    action: JobAction,
    key: &'static str,
    verb: &'static str,
    confirm: &'static str,
    effect: &'static str,
}

impl LogJobAction {
    const ALL: &'static [JobAction] = &[
        JobAction::Resume,
        JobAction::Stop,
        JobAction::Cancel,
        JobAction::Delete,
    ];

    fn from_action(action: JobAction, job: &crate::backend::ActivityJob) -> Option<Self> {
        let (key, verb, confirm, effect) = match action {
            JobAction::Cancel => (
                "job-cancel-preview",
                "Cancel",
                "Confirm cancellation",
                if job.state == "paused" {
                    "This cancels the paused job. Its logs stay available."
                } else {
                    "This job is queued. Cancelling prevents it from starting."
                },
            ),
            JobAction::Resume => (
                "job-resume-preview",
                "Resume",
                "Resume from checkpoint",
                "Queue this job to continue from its saved checkpoint.",
            ),
            JobAction::Stop => (
                "job-stop-preview",
                "Stop",
                "Confirm stop",
                if job.stop_pauses {
                    "This pauses Actor seed at its saved checkpoint. Resume continues from that progress."
                } else {
                    "This stops the job and its running stages. The logs stay available."
                },
            ),
            JobAction::Delete => (
                "job-delete-preview",
                "Delete",
                "Delete permanently",
                "This permanently removes the job, its child jobs, and their stored logs.",
            ),
            _ => return None,
        };
        Some(Self {
            action,
            key,
            verb,
            confirm,
            effect,
        })
    }

    fn dismiss(self, state: &mut State, tx: &mut Tx) {
        if matches!(state.job_actions.response, Load::Loading) {
            return;
        }
        state.job_actions.confirmation = None;
        let return_key = if state.job_action_disabled_reason(self.action).is_none() {
            self.key
        } else {
            "jobs-back-to-list"
        };
        tx.focus(return_key, tx.focus_visible());
    }

    fn button(self, state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
        ActionButton::new(format!("{} job", self.verb))
            .key(self.key)
            .finish(if self.action == JobAction::Resume {
                MetalFinish::FracturedConfirm
            } else {
                MetalFinish::FracturedDanger
            })
            .on_press_tx(move |state: &mut State, tx| {
                state.preview_job_action(self.action);
                if state.job_actions.confirmation.is_some() {
                    tx.focus(KEEP_JOB_KEY, tx.focus_visible());
                }
            })
            .build(
                kit,
                preferences,
                (!preferences.matte()).then_some(&state.pointer_offset),
            )
    }
}

fn log_job_confirmation(
    state: &State,
    confirmation: &JobActionConfirmation,
    action: LogJobAction,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let pending = matches!(state.job_actions.response, Load::Loading);
    let unavailable = (!pending)
        .then(|| state.job_action_disabled_reason(action.action))
        .flatten();
    let description = if pending {
        "Preparing the request…"
    } else {
        unavailable.as_deref().unwrap_or(action.effect)
    };
    let title = if confirmation.title.is_empty() {
        "this job"
    } else {
        &confirmation.title
    };
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let resuming = action.action == JobAction::Resume;
    let keep = ActionButton::new(if resuming { "Stay paused" } else { "Keep job" })
        .key(KEEP_JOB_KEY)
        .finish(MetalFinish::Gunmetal)
        .disabled(pending)
        .on_press_tx(move |state: &mut State, tx| action.dismiss(state, tx))
        .build(kit, preferences, pointer_ref);
    let confirm = ActionButton::new(action.confirm)
        .key(CONFIRM_JOB_ACTION_KEY)
        .finish(if resuming {
            MetalFinish::FracturedConfirm
        } else {
            MetalFinish::FracturedDanger
        })
        .busy(pending)
        .disabled(unavailable.is_some())
        .on_press_tx(|state: &mut State, tx| {
            state.confirm_job_action();
            state.restore_deleted_job_focus(tx);
        })
        .build(kit, preferences, pointer_ref);
    let buttons = rune::row().w_full().center_y().flex_wrap().justify_end();
    card(
        state,
        preferences,
        if resuming {
            StatusTone::Accent
        } else {
            StatusTone::Warn
        },
        rune::col()
            .key("job-action-confirmation")
            .child(
                heading(format!("{} {title}?", action.verb), kit)
                    .role("heading")
                    .wrap_anywhere(),
            )
            .child(quiet(description, kit))
            .child(buttons.gap(8.0).child(keep).child(confirm))
            .on_key(move |state: &mut State, event, tx| {
                if event.key != Key::Escape {
                    return false;
                }
                if !tx.key_repeat() {
                    action.dismiss(state, tx);
                }
                true
            }),
    )
}

fn job_resources_panel(detail: &crate::backend::JobDetail, kit: &Kit) -> Option<El> {
    if !crate::backend::job_is_active(&detail.job.state) {
        return None;
    }
    let resources = match &detail.resources {
        Load::Ready(Some(resources)) => resources,
        Load::Failed(message) => return Some(quiet(message.clone(), kit).role("status")),
        _ => return None,
    };
    let requested = crate::resource_settings::resource_amounts(resources.requested);
    let mut panel = rune::col()
        .key("job-resource-accounting")
        .w_full()
        .gap(4.0)
        .child(quiet(format!("Requested · {requested}"), kit));
    if let Some(grant) = resources.granted {
        let granted = crate::resource_settings::resource_amounts(grant);
        panel = panel.child(quiet(format!("Granted · {granted}"), kit));
    } else {
        panel = panel.child(quiet("Grant pending", kit));
    }
    if let Some(wait) = resources.waiting {
        panel = panel.child(quiet(wait.detail(), kit));
    }
    Some(panel.child(quiet(
        format!("Resource settings generation {}", resources.generation),
        kit,
    )))
}

fn run_monitor(
    state: &State,
    detail: &crate::backend::JobDetail,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let job = &detail.job;
    let times = [
        job_timestamp("Active since", &job.active_since),
        job_timestamp("Finished", &job.finished_at),
    ];
    let stages = detail
        .stages
        .iter()
        .filter(|stage| !stage.operation.is_empty());
    let can_read = state.permission(Permission::ReadWorkstationActivity);
    let latest_attempt = state
        .scoped_logs
        .rows
        .iter()
        .find(|row| can_read && row.job_id == job.id && !row.attempt_id.is_empty());
    let logs = can_read.then(|| {
        ActionButton::new("Jump to logs")
            .key("run-monitor-logs")
            .finish(MetalFinish::Gunmetal)
            .on_press_tx(|state: &mut State, tx| {
                state.reveal_operational_logs();
                tx.scroll_into_view(crate::logs::SECTION_KEY);
                tx.focus(crate::logs::SECTION_KEY, tx.focus_visible());
            })
            .build(
                kit,
                preferences,
                (!preferences.matte()).then_some(&state.pointer_offset),
            )
    });
    rune::col()
        .key("run-monitor")
        .w_full()
        .gap(6.0)
        .child(
            rune::row()
                .flex_wrap()
                .center_y()
                .gap(8.0)
                .child(heading("Run monitor", kit).role("heading").grow(1.0))
                .children(logs),
        )
        .children(times.into_iter().flatten().map(|at| quiet(at, kit)))
        .children(latest_attempt.map(|row| {
            quiet(
                format!(
                    "Latest logged attempt · {}",
                    truncate_id(&row.attempt_id, 40)
                ),
                kit,
            )
            .label(format!("Latest logged attempt · {}", row.attempt_id))
        }))
        .children(stages.map(|stage| {
            let name = fleetworks_contracts::job_display_name(&stage.operation, "");
            let status = if stage.state.is_empty() {
                "Unavailable"
            } else {
                job_state_label(&stage.state)
            };
            let tone = if stage.state == "completed" {
                StatusTone::Ok
            } else {
                state_tone(&stage.state)
            };
            rune::row()
                .key(format!("run-monitor-stage-{}", stage.operation))
                .w_full()
                .flex_wrap()
                .center_y()
                .gap(6.0)
                .child(quiet(name, kit).grow(1.0))
                .child(ui_components::status_pill(status, None, tone, kit))
        }))
}

fn job_logs(state: &State, preferences: ViewPreferences, kit: &Kit, detail_width: f32) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let wide = detail_width >= JOB_COLUMNS_MIN_WIDTH;
    let back = ActionButton::new("Back to jobs")
        .key("jobs-back-to-list")
        .icon(&icons::CHEVRON_LEFT)
        .finish(MetalFinish::Gunmetal)
        .on_press_tx(|state: &mut State, tx| {
            if let Some(id) = state.back_to_jobs() {
                if matches!(&state.backend.jobs, Load::Ready(jobs)
                    if jobs.rows.iter().any(|job| job.id == id))
                {
                    let key = activity_job_key(&id);
                    tx.scroll_into_view(&key);
                    tx.focus(key, tx.focus_visible());
                } else {
                    tx.focus("nav-jobs", tx.focus_visible());
                }
            }
        })
        .build(kit, preferences, pointer_ref);
    let mut actions = rune::row()
        .key("job-logs-actions")
        .min_w(0.0)
        .flex_wrap()
        .gap(8.0)
        .center_y();
    let mut action_feedback = Vec::new();
    let mut detail_col = rune::col().gap(12.0);
    let mut wide_title = None;
    let mut wide_progress = None;
    if let Some(message) = load_view(
        &state.backend.detail,
        "No details have been observed for the selected job.",
        || ui_components::skeleton_job_detail(preferences, kit),
        kit,
    ) {
        detail_col = detail_col.child(message);
    }
    if let Load::Ready(detail) = &state.backend.detail {
        let detail_title = detail.job.display_name();
        let job = &detail.job;
        let resources = match &detail.resources {
            Load::Ready(Some(resources)) if crate::backend::job_is_active(&job.state) => {
                Some(resources)
            }
            _ => None,
        };
        let waiting = job
            .resource_wait()
            .or_else(|| resources.and_then(|resource| resource.waiting));
        let draining =
            job.resource_draining() || resources.is_some_and(|resource| resource.draining);
        let (label, tone) = if draining {
            ("Draining", StatusTone::Warn)
        } else if let Some(wait) = waiting {
            (wait.label(), StatusTone::Warn)
        } else {
            (job_activity_label(job), state_tone(&job.state))
        };
        let phase = job.visible_phase().trim();
        let error_summary = job_error_summary(&detail.job);
        let title = rune::col()
            .key("job-detail-title")
            .gap(4.0)
            .min_w(160.0)
            .child(crate::views::task_heading(detail_title, kit))
            .child(quiet(format!("{} · Workstation activity", job.id), kit).wrap_anywhere());
        let status = ui_components::status_pill(label, None, tone, kit).self_start();
        let mut progress = rune::col()
            .key("job-recorded-progress")
            .w_full()
            .gap(5.0)
            .child(status);
        let measured_progress =
            job.progress_done
                .zip(job.progress_total)
                .and_then(|(done, total)| {
                    let percent =
                        progress_percentage(u64::try_from(done).ok()?, u64::try_from(total).ok()?)?;
                    Some((done, total, percent))
                });
        if let Some((done, total, percent)) = measured_progress {
            let frac = done as f32 / total as f32;
            let prefix = if phase.is_empty() { "Progress" } else { phase };
            let description = format!("{prefix} · {done} / {total} ({percent}%)");
            let meter = Progress::new(Some(frac));
            let meter = if wide {
                progress = progress.child(
                    rune::row()
                        .gap(9.0)
                        .center_y()
                        .flex_wrap()
                        .child(crate::views::task_heading(format!("{percent}%"), kit).a11y_hidden())
                        .child(quiet(format!("{done} / {total} · {prefix}"), kit).a11y_hidden()),
                );
                meter.build(kit).label(description)
            } else {
                meter.label(description).build(kit)
            };
            progress = progress.child(meter.a11y_value(format!("{percent}%")).w_full());
        } else {
            let known_done = detail.job.progress_done.filter(|done| *done >= 0);
            let progress_label = match (phase.is_empty(), known_done) {
                (false, Some(done)) => format!("{phase} · {done} processed"),
                (true, Some(done)) => format!("{done} processed"),
                (false, None) => format!("Phase: {phase}"),
                (true, None) => detail.job.state.clone(),
            };
            if crate::backend::job_is_active(&detail.job.state)
                || known_done.is_some()
                || !phase.is_empty()
            {
                progress = progress.child(quiet(progress_label, kit).role("status"));
            }
        }
        if detail.private_details_available
            && job.private_details_available
            && !job.status_only
            && !draining
            && waiting.is_none()
            && state
                .backend
                .refresh_error(crate::backend::ReadKind::JobDetail)
                .is_none()
            && (job.state.eq_ignore_ascii_case("running")
                || job.state.eq_ignore_ascii_case("active"))
        {
            progress = progress.child(
                crate::material::skeleton_block(
                    None,
                    None,
                    4.0,
                    2.0,
                    StatusTone::Cyan,
                    preferences,
                )
                .key("job-execution-activity"),
            );
        }
        let mut details = rune::col().gap(10.0);
        if wide {
            wide_title = Some(title);
            wide_progress = Some(progress);
        } else {
            details = details.child(title).child(progress);
        }
        if !detail.private_details_available
            || !detail.job.private_details_available
            || detail.job.status_only
        {
            details = details.child(quiet(
                "Private details and logs are unavailable for this shared job.",
                kit,
            ));
        } else {
            details = details
                .child(run_monitor(state, detail, preferences, kit))
                .children(job_resources_panel(detail, kit));
            if !error_summary.is_empty() {
                details = details.child(line(error_summary, kit).role("alert"));
            }
            if state.analysis_supported() && detail.job.operation == crate::analysis::JOB_OPERATION
            {
                if state.can_return_to_analysis_runbook(&detail.job.id) {
                    let id = detail.job.id.clone();
                    actions = actions.child(
                        ActionButton::new("Return to runbook")
                            .key("analysis-job-return-runbook")
                            .icon(&icons::OBSERVE)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.return_to_analysis_runbook(&id, tx)
                            })
                            .build(kit, preferences, pointer_ref),
                    );
                }
                let id = detail.job.id.clone();
                let completed = matches!(detail.job.state.as_str(), "completed" | "succeeded");
                actions = actions.child(
                    ActionButton::new(if completed {
                        "View findings"
                    } else {
                        "View analysis run"
                    })
                    .key("analysis-job-findings")
                    .icon(&icons::OBSERVE)
                    .on_press_tx(move |state: &mut State, tx| {
                        if completed {
                            state.open_completed_analysis_job(id.clone(), tx);
                        } else {
                            state.open_analysis_job(id.clone(), tx);
                        }
                    })
                    .build(kit, preferences, pointer_ref),
                );
                if detail.stages.is_empty() {
                    if let Some(run) = state
                        .analysis
                        .run
                        .as_ref()
                        .filter(|run| run.job_id == detail.job.id)
                    {
                        details =
                            details.child(crate::analysis_views::run_panel(run, preferences, kit));
                    }
                }
            }
            let confirmation = state
                .job_actions
                .confirmation
                .as_ref()
                .filter(|item| item.job_id == detail.job.id);
            let retry_confirmation = confirmation.filter(|item| item.action == JobAction::Retry);
            let log_confirmation = confirmation.and_then(|pending| {
                LogJobAction::from_action(pending.action, &detail.job)
                    .map(|action| (pending, action))
            });
            let is_actor_seed =
                matches!(detail.job.operation.as_str(), "actor_seed" | "seed_actors");
            if let Some(confirmation) = retry_confirmation.filter(|_| is_actor_seed) {
                action_feedback.push(actor_seed_retry_confirmation(
                    state,
                    confirmation,
                    kit,
                    preferences,
                ));
            } else if detail.job.state == "failed"
                && detail.job.can_retry
                && (confirmation.is_none() || retry_confirmation.is_some())
            {
                let retry_reason = state.job_action_disabled_reason(JobAction::Retry);
                let retry_busy = matches!(state.job_actions.response, Load::Loading);
                actions = actions.child(
                    ActionButton::new("Retry job")
                        .key(JOB_RETRY_KEY)
                        .icon(&icons::REFRESH)
                        .finish(MetalFinish::Fractured)
                        .busy(retry_busy)
                        .disabled(retry_reason.is_some())
                        .on_press_tx(move |state: &mut State, tx| {
                            state.preview_job_action(JobAction::Retry);
                            if is_actor_seed && state.job_actions.confirmation.is_some() {
                                tx.focus(JOB_RETRY_CONFIRM_KEY, tx.focus_visible());
                            }
                        })
                        .build(kit, preferences, pointer_ref),
                );
                if let Some(reason) = retry_reason {
                    action_feedback.push(quiet(reason, kit));
                }
            }
            if let Some(confirmation) = retry_confirmation.filter(|_| !is_actor_seed) {
                let confirming = matches!(state.job_actions.response, Load::Loading);
                let confirm_button = ActionButton::new("Confirm retry")
                    .key(JOB_RETRY_CONFIRM_KEY)
                    .icon(&icons::SHIELD_CHECK)
                    .finish(MetalFinish::FracturedConfirm)
                    .busy(confirming)
                    .on_press(|state: &mut State| state.confirm_job_action())
                    .build(kit, preferences, pointer_ref);
                let cancel_button = ActionButton::new("Keep current job state")
                    .finish(MetalFinish::Gunmetal)
                    .on_press(|state: &mut State| {
                        state.job_actions.confirmation = None;
                    })
                    .build(kit, preferences, pointer_ref);
                let action_buttons = rune::row()
                    .w_full()
                    .center_y()
                    .flex_wrap()
                    .justify_end()
                    .gap(8.0)
                    .child(confirm_button)
                    .child(cancel_button);
                action_feedback.push(card(
                    state,
                    preferences,
                    StatusTone::Accent,
                    rune::col()
                        .key("job-action-confirmation")
                        .gap(8.0)
                        .child(heading(
                            format!("Confirm retry for {}", confirmation.title),
                            kit,
                        ))
                        .child(quiet(
                            format!(
                                "{} · re-queues the failed task with a fresh request identity.",
                                confirmation.job_id
                            ),
                            kit,
                        ))
                        .child(action_buttons),
                ));
            }
            let matching_attempt = state
                .job_actions
                .attempt
                .as_ref()
                .filter(|(item, _)| item.job_id == detail.job.id)
                .map(|(item, _)| item.action);
            match &state.job_actions.response {
                Load::Loading if matching_attempt.is_some() => {
                    let label = match matching_attempt {
                        Some(JobAction::Cancel) => "Submitting cancellation…",
                        Some(JobAction::Resume) => "Queuing resume…",
                        Some(JobAction::Stop) => "Requesting stop…",
                        Some(JobAction::Delete) => "Deleting job and logs…",
                        _ => "Submitting retry…",
                    };
                    action_feedback.push(ui_components::async_status_strip(
                        "job-action-loading",
                        label,
                        "Waiting for the backend receipt",
                        true,
                        StatusTone::Accent,
                        preferences,
                        kit,
                    ));
                }
                Load::Ready(receipt) if receipt.receipt.job_id == detail.job.id => {
                    let label = match receipt.receipt.action {
                        JobAction::Cancel => "Job cancelled",
                        JobAction::Resume => "Resume queued",
                        JobAction::Retry => "Retry queued",
                        JobAction::Stop if receipt.receipt.state == "paused" => "Job paused",
                        JobAction::Stop => "Job stopped",
                        JobAction::Delete => "Job and logs deleted",
                        _ => "Job action completed",
                    };
                    action_feedback.push(
                        ui_components::async_status_strip(
                            "job-action-receipt",
                            label,
                            format!(
                                "Action {} · state {}",
                                receipt.receipt.action_id, receipt.receipt.state
                            ),
                            false,
                            StatusTone::Ok,
                            preferences,
                            kit,
                        )
                        .role("status"),
                    );
                }
                Load::Failed(error) if matching_attempt.is_some() => {
                    action_feedback.push(line(error.clone(), kit).role("alert"));
                    actions = actions.child(
                        ActionButton::new("Retry exact request")
                            .key("job-action-retry-exact")
                            .icon(&icons::REFRESH)
                            .finish(MetalFinish::Fractured)
                            .on_press_tx(|state: &mut State, tx| {
                                state.retry_exact_job_action();
                                state.restore_deleted_job_focus(tx);
                            })
                            .build(kit, preferences, pointer_ref),
                    );
                }
                Load::Failed(error) if state.job_actions.attempt.is_none() => {
                    action_feedback.push(line(error.clone(), kit).role("alert"));
                }
                _ => {}
            }
            if let Some(message) = &state.job_actions.message {
                action_feedback.push(line(message.clone(), kit).role("status"));
            }
            if let Some(result) = &detail.maintenance_result {
                details = details.child(result.view(kit));
            }
            let worker_summary = job_worker_sync_summary(&detail.job);
            let log_actions = LogJobAction::ALL
                .iter()
                .copied()
                .filter(|action| {
                    confirmation.is_none() && state.job_action_disabled_reason(*action).is_none()
                })
                .filter_map(|action| LogJobAction::from_action(action, &detail.job))
                .map(|action| action.button(state, kit, preferences));
            actions =
                actions
                    .children(log_actions)
                    .children(crate::activity_triage::explain_job_button(
                        state,
                        kit,
                        preferences,
                    ));
            if detail.job.action_reason_code == "actor_index_settling"
                && state.permission(Permission::DeleteJob)
            {
                action_feedback.extend(
                    state
                        .job_action_disabled_reason(JobAction::Delete)
                        .map(|reason| quiet(reason, kit).role("status")),
                );
            }
            if let Some((confirmation, action)) = log_confirmation {
                action_feedback.push(log_job_confirmation(
                    state,
                    confirmation,
                    action,
                    kit,
                    preferences,
                ));
            }
            let mut logs_body = rune::col().w_full().gap(8.0).child(
                rune::row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(
                        heading("Operational logs", kit)
                            .key(crate::logs::SECTION_KEY)
                            .role("heading")
                            .focusable(true)
                            .focus_ring(2.0, 2.0, kit.c.border_focus)
                            .grow(1.0),
                    )
                    .child(ui_components::status_pill(
                        if worker_summary.is_empty() || detail.job.state == "paused" {
                            job_state_label(&detail.job.state)
                        } else {
                            &worker_summary
                        },
                        None,
                        tone,
                        kit,
                    )),
            );

            // One status strip with one key. Its title follows the job and the live toggle, never
            // the individual request, so follow polls do not swap text or resize the section.
            let job_active = crate::backend::job_is_active(&detail.job.state)
                && state.scoped_logs.status != LogStatus::Unavailable;
            let strip = if job_active && state.scoped_logs.following {
                Some(("Live", format!("Worker: {worker_summary}"), tone))
            } else if job_active {
                Some((
                    "Job active",
                    format!("Phase: {worker_summary}"),
                    StatusTone::Info,
                ))
            } else if state.scoped_logs.status == LogStatus::Loading {
                Some((
                    "Reading summaries",
                    format!("Worker: {worker_summary}"),
                    StatusTone::Info,
                ))
            } else {
                None
            };
            if let Some((strip_title, strip_detail, strip_tone)) = strip {
                logs_body = logs_body.child(ui_components::async_status_strip(
                    "logs-status",
                    strip_title,
                    strip_detail,
                    true,
                    strip_tone,
                    preferences,
                    kit,
                ));
            }
            if let Some(message) = &state.scoped_logs.message {
                logs_body = logs_body.child(line(message.clone(), kit).role("status"));
                if !state.scoped_logs.busy()
                    && matches!(
                        state.scoped_logs.status,
                        LogStatus::Unavailable | LogStatus::RestartRequired
                    )
                {
                    logs_body = logs_body.child(
                        ActionButton::new("Refresh logs")
                            .finish(MetalFinish::ObsidianPill)
                            .on_press(|state: &mut State| state.refresh_operational_logs())
                            .build(kit, preferences, pointer_ref),
                    );
                }
            }
            // A read that already resolved stays resolved while a follow or older read runs.
            let resolved = matches!(
                state.scoped_logs.status,
                LogStatus::Ready | LogStatus::DisplayLimit
            );
            if state.scoped_logs.rows.is_empty() && (!state.scoped_logs.busy() || resolved) {
                // Three different states: not read yet, read with no events, and a failed read.
                // A failed read shows its own message and Refresh button above.
                match state.scoped_logs.status {
                    LogStatus::Idle => {
                        logs_body = logs_body
                            .child(quiet("Logs for this job have not been read yet.", kit));
                    }
                    LogStatus::Ready | LogStatus::DisplayLimit => {
                        logs_body = logs_body.child(quiet(
                            "No safe operational summaries are available for this job.",
                            kit,
                        ));
                    }
                    _ => {}
                }
            }
            if state.scoped_logs.rows.is_empty() && state.scoped_logs.busy() && !resolved {
                logs_body = logs_body.child(ui_components::skeleton_log_table(preferences, kit));
            } else if !state.scoped_logs.rows.is_empty()
                || matches!(
                    state.scoped_logs.status,
                    LogStatus::Ready | LogStatus::DisplayLimit
                )
            {
                logs_body = logs_body.child(safe_log_table(
                    state,
                    kit,
                    detail_width,
                    preferences,
                    pointer_ref,
                ));
                if state.scoped_logs.can_load_older() {
                    logs_body = logs_body.child(
                        ActionButton::new("Load older summaries")
                            .key("logs-load-older")
                            .finish(MetalFinish::ObsidianPill)
                            .on_press_tx(|state: &mut State, tx| {
                                state.log_event(crate::logs::LogEvent::Older, tx)
                            })
                            .build(kit, preferences, pointer_ref),
                    );
                    if state.scoped_logs.auto_load_older() {
                        // A one-pixel sentinel, new for every loaded count: coming on screen
                        // loads one older page, and a page that leaves it on screen loads
                        // another.
                        logs_body = logs_body.child(
                            rune::el()
                                .key(format!("logs-near-end-{}", state.scoped_logs.rows.len()))
                                .size(1.0, 1.0)
                                .a11y_hidden()
                                .on_visible(|state: &mut State, on_screen, tx| {
                                    state.logs_near_end(on_screen, tx)
                                }),
                        );
                    }
                }
            }

            let logs_open = state.activity_tab == crate::logs::ActivityTab::Logs;
            actions = actions.child(
                ActionButton::new(if logs_open { "Hide logs" } else { "Logs" })
                    .key("job-logs-disclosure")
                    .icon(if logs_open {
                        &icons::CHEVRON_DOWN
                    } else {
                        &icons::CHEVRON_RIGHT
                    })
                    .finish(MetalFinish::Gunmetal)
                    .on_press(|state: &mut State| {
                        if state.activity_tab == crate::logs::ActivityTab::Logs {
                            state.select_activity_tab(crate::logs::ActivityTab::Jobs);
                        } else {
                            state.reveal_operational_logs();
                        }
                    })
                    .build(kit, preferences, pointer_ref)
                    .expanded(logs_open),
            );
            if logs_open {
                details = details.child(logs_body);
            }
        }
        detail_col = detail_col.child(card(state, preferences, tone, details));
    }
    let mut toolbar = rune::col().key("job-logs-toolbar").w_full().gap(8.0);
    if let (Some(title), Some(progress)) = (wide_title, wide_progress) {
        toolbar = toolbar
            .child(
                rune::row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(title.grow(1.0))
                    .child(back),
            )
            .child(material::glass_panel(
                rune::col()
                    .w_full()
                    .padding(12.0)
                    .gap(7.0)
                    .child(progress)
                    .child(actions.w_full().justify_end()),
                preferences,
            ));
    } else {
        toolbar = toolbar.child(
            rune::row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(back)
                .child(rune::spacer())
                .child(actions),
        );
    }
    rune::col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            rune::col()
                .w_full()
                .px(20.0)
                .pt(12.0)
                .gap(8.0)
                .child(toolbar)
                .children(action_feedback),
        )
        .child(scroll(detail_col, "jobs-logs-body"))
}

/// The newest log row is at the top of the table. Its drawn position against the table's own
/// top tells whether the reader has scrolled away from it, from the same layout the renderer
/// draws, with no view commit while the answer is unchanged. shortcut: the signal comes from the
/// newest row's own drawn rect, so a jump that unmounts it without it first moving off the top
/// (dragging the scroll bar far) keeps the previous answer until it mounts again.
fn safe_log_table(
    state: &State,
    kit: &Kit,
    available_width: f32,
    preferences: ViewPreferences,
    pointer_ref: Option<&rune::Live<[f32; 2]>>,
) -> El {
    let style = rune_kit::TableStyle::from_kit(kit);
    let table_rect = rune::Live::new([0.0_f32; 4]);
    let newest_rect = table_rect.clone();
    let mut table = Table::new(
        |state: &State| &state.scoped_logs.table,
        |state: &mut State| &mut state.scoped_logs.table,
        |state: &State| state.scoped_logs.rows.len(),
        |state: &State, index| state.scoped_logs.rows[index].id.as_str().into(),
    )
    .name("Loaded safe operational log summaries");
    if available_width >= 320.0 {
        let timestamp_width = if available_width < 500.0 {
            112.0
        } else {
            176.0
        };
        table = table.column(
            TableColumn::new("timestamp", "Timestamp")
                .width(timestamp_width)
                .min(timestamp_width)
                .resizable(false),
        );
    }
    if available_width >= 180.0 {
        table = table.column(
            TableColumn::new("severity", "Severity")
                .width(92.0)
                .min(88.0)
                .resizable(false),
        );
    }
    let table = table
        .column(
            TableColumn::new("message", "Safe summary")
                .flex(1.0)
                .min(0.0)
                .resizable(false),
        )
        .cell(move |state: &State, index, column| {
            let row = &state.scoped_logs.rows[index];
            match column {
                // The newest row's own text reports where it is drawn. It repeats the kit's text
                // cell (font, color, truncation) so the row looks as every other row does, and
                // adds no column or hidden element for assistive technology to meet.
                "message" if index == 0 => Cell::el(
                    rune::text(row.message.clone())
                        .font(style.font)
                        .color(style.text)
                        .truncate()
                        .shrink()
                        .min_w(0.0)
                        .help_when_truncated(row.message.clone())
                        .on_drawn_layout_tx({
                            let table_rect = newest_rect.clone();
                            move |state: &mut State, rect: [f32; 4], tx| {
                                // The newest row's centre when the reader is at the top.
                                let at_top = table_rect.get()[1]
                                    + style.header_height
                                    + style.row_height * 0.5;
                                // Away once it has moved up by half a row.
                                let away =
                                    rect[1] + rect[3] * 0.5 < at_top - style.row_height * 0.5;
                                if !state.scoped_logs.set_away(away) {
                                    tx.live_only();
                                }
                            }
                        }),
                ),
                "timestamp" => Cell::text(row.ts.clone()).mono().muted(),
                "severity" => Cell::text(row.severity.clone()),
                _ => Cell::text(row.message.clone()),
            }
        })
        .build(state, kit)
        .w_full()
        .h(224.0)
        .min_h(224.0)
        .grow(0.0)
        .fill(kit.c.surface_base)
        .drawn_rect_into(&table_rect);
    let mut body = rune::col().gap(8.0);
    let unread = state.scoped_logs.unread();
    // The marker row is always present, empty at zero, so the table never shifts when the count
    // first rises. The count is text and the control a labelled button, so nothing depends on
    // color. The jump is the runtime's own scroll request, which lands at once under reduced
    // motion.
    let mut marker = rune::row()
        .key("logs-unread")
        .w_full()
        .min_h(if state.scoped_logs.following || unread > 0 {
            44.0
        } else {
            0.0
        })
        .gap(8.0)
        .center_y();
    if unread > 0 {
        marker = marker
            .child(ui_components::status_pill(
                format!(
                    "{unread} new log {}",
                    if unread == 1 { "line" } else { "lines" }
                ),
                None,
                StatusTone::Info,
                kit,
            ))
            .child(
                ActionButton::new("Jump to newest")
                    .key("logs-jump-newest")
                    .finish(MetalFinish::ObsidianPill)
                    .on_press_tx(|state: &mut State, tx| {
                        if let Some(id) = state.scoped_logs.jump_to_newest() {
                            tx.scroll_into_view_in(crate::logs::TABLE_KEY, id);
                        }
                    })
                    .build(kit, preferences, pointer_ref),
            );
    }
    body = body.child(marker);
    body = body.child(table).child(quiet(
        count_label(state.scoped_logs.rows.len() as u64, "loaded log entry"),
        kit,
    ));
    if let Some(selected) = state
        .scoped_logs
        .table
        .cursor()
        .and_then(|id| state.scoped_logs.rows.iter().find(|row| row.id == id))
    {
        body = body.child(
            rune::col()
                .gap(4.0)
                .key("logs-selected-detail")
                .child(heading("Selected safe log summary", kit))
                .child(quiet(
                    format!("{} · {} · {}", selected.ts, selected.severity, selected.app),
                    kit,
                ))
                .child(line(selected.message.clone(), kit).key("logs-selected-summary")),
        );
    }
    body
}

fn maintenance_preflight_status(
    state: &State,
    operation: MaintenanceOperation,
    preflight: &crate::maintenance::MaintenancePreflight,
) -> (&'static str, StatusTone, bool) {
    if matches!(state.maintenance.upload, Load::Loading)
        && operation == MaintenanceOperation::SeedActors
    {
        return ("Uploading…", StatusTone::Accent, true);
    }
    let queuing_for_op = (matches!(state.maintenance.receipt, Load::Loading)
        || state.maintenance.busy())
        && (state.maintenance.active_operation == Some(operation)
            || state.maintenance.pending_preview == Some(operation)
            || state
                .maintenance
                .confirmation
                .as_ref()
                .is_some_and(|c| c.operation == operation));
    if queuing_for_op {
        return ("Queuing…", StatusTone::Accent, true);
    }
    if matches!(state.readiness, Load::Pending | Load::Loading) {
        return ("Checking…", StatusTone::Info, true);
    }
    let (label, tone) = preflight.status_label();
    (label, tone, false)
}

fn operation_key(operation: MaintenanceOperation) -> &'static str {
    match operation {
        MaintenanceOperation::SeedActors => "seed",
        MaintenanceOperation::ReindexActors => "reindex",
        _ => "other",
    }
}

fn operation_job_card_status(
    state: &State,
    operation: MaintenanceOperation,
    preferences: ViewPreferences,
    kit: &Kit,
    pointer_ref: Option<&rune::Live<[f32; 2]>>,
) -> Option<El> {
    let record = state.maintenance.operation_job(operation)?;
    let job_id = record.job_id.clone();
    let short_id = truncate_id(&job_id, 24);
    let fallback_job = match (&state.backend.detail, &state.backend.jobs) {
        (Load::Ready(detail), _) if detail.job.id == job_id => {
            Some((&detail.job, detail.maintenance_result.as_ref()))
        }
        (_, Load::Ready(jobs)) => jobs
            .rows
            .iter()
            .find(|job| job.id == job_id)
            .map(|job| (job, None)),
        _ => None,
    };
    let observed = record
        .detail
        .as_ref()
        .map(|detail| (&detail.job, detail.maintenance_result.as_ref()))
        .or(fallback_job);

    let (title, detail_text, tone, active_progress) = match observed {
        Some((job, _))
            if crate::backend::job_is_active(&job.state)
                || (operation == MaintenanceOperation::SeedActors && job.state == "paused") =>
        {
            let stage_title = match job.state.as_str() {
                "running" => "Running",
                "paused" => "Paused",
                "retry_scheduled" => "Retrying",
                _ => "Queued",
            };
            let phase = job.phase.trim();
            let count_text = match (
                job.progress_done.filter(|d| *d >= 0),
                job.progress_total.filter(|t| *t > 0),
            ) {
                (Some(done), Some(total)) => Some(format!("{done} / {total}")),
                (Some(done), None) => Some(format!("{done} processed")),
                _ => None,
            };
            let mut parts = vec![format!("Job {short_id}")];
            if job.state == "paused" {
                parts.push("Checkpoint saved".into());
            } else if !phase.is_empty() {
                parts.push(phase.to_owned());
            }
            if let Some(counts) = count_text {
                parts.push(counts);
            }
            let frac = job
                .progress_done
                .zip(job.progress_total)
                .filter(|(done, total)| *done >= 0 && *total > 0)
                .map(|(done, total)| (done.min(total) as f32 / total as f32).clamp(0.0, 1.0));
            (
                stage_title.to_owned(),
                parts.join(" · "),
                state_tone(&job.state),
                frac,
            )
        }
        Some((job, result)) if job.state == "completed" => {
            let seed_count = if operation == MaintenanceOperation::SeedActors {
                let job_count =
                    job.progress_done
                        .zip(job.progress_total)
                        .and_then(|(done, total)| {
                            Some((u64::try_from(done).ok()?, u64::try_from(total).ok()?))
                        });
                result
                    .and_then(|result| result.processed.zip(result.total))
                    .or(job_count)
                    .filter(|(done, total)| *total > 0 && done <= total)
            } else {
                None
            };
            let outcome = match operation {
                MaintenanceOperation::SeedActors => seed_count.map_or_else(
                    || "Completed".to_owned(),
                    |(done, total)| format!("Completed ({done}/{total})"),
                ),
                MaintenanceOperation::ReindexActors => {
                    if result.and_then(|r| r.reader_visible) == Some(false) {
                        "Index built".to_owned()
                    } else {
                        "Search index ready".to_owned()
                    }
                }
                _ => "Completed".to_owned(),
            };
            let mut parts = vec![format!("Job {short_id}")];
            if operation == MaintenanceOperation::SeedActors {
                parts.insert(0, "Actors seeded".to_owned());
            }
            if let Some(res) = result {
                if let Some(processed) = res.processed.filter(|_| seed_count.is_none()) {
                    parts.push(res.total.map_or_else(
                        || format!("{processed} processed"),
                        |total| format!("{processed} / {total} processed"),
                    ));
                } else if let Some(scanned) = res.scanned {
                    parts.push(res.total.map_or_else(
                        || format!("{scanned} scanned"),
                        |total| format!("{scanned} / {total} scanned"),
                    ));
                }
                if let Some(candidate) = res
                    .candidate_model_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                {
                    parts.push(format!("Candidate {}", truncate_id(candidate, 18)));
                }
            }
            (outcome, parts.join(" · "), StatusTone::Ok, None)
        }
        Some((job, _)) => {
            let summary = if job.error_summary.is_empty() {
                format!("Job {short_id} · {}", job.state)
            } else {
                format!("Job {short_id} · {}", job.error_summary)
            };
            (
                format!("Job {}", job.state),
                summary,
                state_tone(&job.state),
                None,
            )
        }
        None => {
            let title = if record.reused {
                "Already running"
            } else {
                "Queued"
            };
            let detail = if record.reused {
                format!("Job {short_id} is already active on the backend · Completion pending")
            } else {
                format!("Accepted job {short_id} · Completion pending")
            };
            (title.to_owned(), detail, StatusTone::Ok, None)
        }
    };

    let op_key = operation_key(operation);
    let mut strip = rune::col()
        .key(format!("maintenance-op-job-{op_key}"))
        .gap(6.0)
        .child(
            ui_components::async_status_strip(
                format!("maintenance-op-strip-{op_key}"),
                title.clone(),
                detail_text,
                false,
                tone,
                preferences,
                kit,
            )
            .label(format!("{title}: Job {job_id}"))
            .role("status"),
        );
    if let Some(frac) = active_progress {
        strip = strip.child(
            Progress::new(Some(frac))
                .label(format!("{title} · Job {short_id}"))
                .build(kit)
                .w_full(),
        );
    }
    if let Some(error) = &record.poll_error {
        strip = strip.child(crate::views::unsynced_glyph(
            &format!("maintenance-op-unsynced-{op_key}"),
            format!("Job status unsynced · {error}"),
            kit,
        ));
    }
    strip = strip.child(
        ActionButton::new("View job")
            .key(format!("maintenance-view-job-{op_key}"))
            .icon(&icons::JOBS)
            .finish(MetalFinish::ObsidianPill)
            .on_press(move |state: &mut State| state.open_job(&job_id))
            .build(kit, preferences, pointer_ref),
    );
    Some(strip)
}

pub(crate) fn maintenance(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let shadow_ref = (!preferences.matte()).then_some(&state.shadow_offset);

    let active_step = match state.seed_stage {
        SeedStage::Seed => 0,
        SeedStage::Maintenance => 1,
    };
    let checking_readiness = matches!(state.readiness, Load::Pending | Load::Loading);
    let refresh_btn = ActionButton::new("Refresh checks")
        .key("maintenance-refresh")
        .icon(&icons::REFRESH)
        .finish(MetalFinish::Gunmetal)
        .status(
            if checking_readiness {
                "Checking…"
            } else {
                "Preflight"
            },
            if checking_readiness {
                StatusTone::Info
            } else {
                StatusTone::Neutral
            },
        )
        .busy(checking_readiness)
        .disabled(!state.connected())
        .on_press(|state: &mut State| state.refresh_page())
        .build(kit, preferences, pointer_ref);

    let stage_picker =
        SegmentedControl::new(&["1. Seed Actors", "2. Search Index"], Some(active_step))
            .label("Maintenance stage")
            .fit()
            .on_pick(|state: &mut State, idx, _| {
                state.seed_stage = match idx {
                    1 => SeedStage::Maintenance,
                    _ => SeedStage::Seed,
                };
            })
            .build(kit);

    let readiness_unsynced = state.readiness_error.as_ref().map(|error| {
        crate::views::unsynced_glyph(
            "maintenance-readiness-unsynced",
            format!("Readiness checks unsynced · {error}"),
            kit,
        )
    });
    let mut body = rune::col()
        .gap(12.0)
        .child(ui_components::section_header(
            Page::Seed.icon(),
            Page::Seed.title(),
            Some("Seed the actor catalog, then make it searchable."),
            readiness_unsynced,
            Some(refresh_btn),
            kit,
        ))
        .child(stage_picker);

    match &state.maintenance.upload {
        Load::Loading => {
            body = body.child(ui_components::async_status_strip(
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
            ));
        }
        Load::Failed(error) => body = body.child(line(error.clone(), kit).role("alert")),
        Load::Ready(upload) => {
            body = body.child(
                ui_components::status_pill(
                    state.maintenance.dataset_validation_label(upload),
                    Some(&icons::SEED),
                    StatusTone::Ok,
                    kit,
                )
                .key("maintenance-dataset-validated"),
            );
        }
        _ => {}
    }

    for (stage_match, label, operation, key, explanation, glyph, finish) in [
        (
            SeedStage::Seed,
            "1. Seed Actors",
            MaintenanceOperation::SeedActors,
            maintenance::SEED_ACTION_KEY,
            "Use a CSV to add or update actors. Existing actors outside this CSV are kept.",
            &icons::SEED,
            MetalFinish::GoldCta,
        ),
        (
            SeedStage::Maintenance,
            "2. Build Search Index",
            MaintenanceOperation::ReindexActors,
            maintenance::REINDEX_ACTION_KEY,
            "Build the actor-search projection from the seeded backend catalog.",
            &icons::BRAIN,
            MetalFinish::Gunmetal,
        ),
    ] {
        let preflight = state.maintenance_preflight(operation);
        let reason = preflight.disabled_reason();
        let (preflight_label, preflight_tone, button_busy) =
            maintenance_preflight_status(state, operation, &preflight);
        let focused = state.seed_stage == stage_match;
        let dataset = match operation {
            MaintenanceOperation::SeedActors => Some(DatasetKind::ActorCatalog),
            _ => None,
        };
        let action_label = if dataset.is_some() {
            "Local CSV"
        } else {
            label
        };
        let mut actions = rune::row().w_full().center_y().flex_wrap().gap(8.0).child(
            ActionButton::new(action_label)
                .key(key)
                .icon(glyph)
                .finish(finish)
                .status(preflight_label, preflight_tone)
                .busy(button_busy)
                .disabled(reason.is_some())
                .on_press_tx(move |state: &mut State, tx| {
                    state.seed_stage = stage_match;
                    if let Some(kind) = dataset {
                        state.maintenance.github_csv_url = None;
                        if cfg!(target_os = "linux") {
                            state.enter_csv_path(kind, tx);
                        } else {
                            state.choose_dataset(kind, tx);
                        }
                    } else {
                        state.preview_maintenance(operation);
                    }
                })
                .build(kit, preferences, pointer_ref),
        );
        if dataset.is_some() {
            actions = actions.child(
                ActionButton::new("Bundled CSV")
                    .key(maintenance::BUNDLED_CSV_KEY)
                    .finish(MetalFinish::Gunmetal)
                    .disabled(reason.is_some())
                    .on_press(|state: &mut State| {
                        state.seed_stage = SeedStage::Seed;
                        state.stage_bundled_actor_csv();
                    })
                    .build(kit, preferences, pointer_ref),
            );
            if cfg!(any(test, feature = "native-github-dataset")) {
                actions = actions.child(
                    ActionButton::new("GitHub CSV")
                        .key(maintenance::GITHUB_CSV_KEY)
                        .finish(MetalFinish::Gunmetal)
                        .disabled(reason.is_some())
                        .on_press_tx(|state: &mut State, tx| {
                            state.seed_stage = SeedStage::Seed;
                            state.open_github_actor_csv(tx);
                        })
                        .build(kit, preferences, pointer_ref),
                );
            }
        }
        let mut operation_card = rune::col()
            .padding(10.0)
            .gap(8.0)
            .child(
                rune::row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(
                        rune::icon(glyph, 15.0)
                            .color(theme::hex(if focused {
                                theme::ACCENT_HOVER
                            } else {
                                theme::TEXT_MUTED
                            }))
                            .a11y_hidden(),
                    )
                    .child(heading(label, kit)),
            )
            .child(actions);
        if dataset.is_some() && focused {
            operation_card = operation_card.children(github_actor_csv_form(
                state,
                reason.is_some(),
                preferences,
                kit,
            ));
        }
        if let Some(reason) = reason {
            operation_card = operation_card.child(quiet(reason, kit));
        } else if focused {
            operation_card = operation_card.child(quiet(explanation, kit));
        }
        if let Some(job_status) =
            operation_job_card_status(state, operation, preferences, kit, pointer_ref)
        {
            operation_card = operation_card.child(job_status);
        }
        if let Some(prompt) = &state.maintenance.csv_path_prompt {
            let matches_card = matches!(
                (operation, prompt.kind),
                (MaintenanceOperation::SeedActors, DatasetKind::ActorCatalog)
            );
            if matches_card {
                operation_card =
                    operation_card.child(csv_path_prompt(prompt, preferences, kit, pointer_ref));
            }
        }
        body = body.child(material::interactive_tile(
            operation_card,
            focused,
            if focused {
                StatusTone::Accent
            } else {
                StatusTone::Neutral
            },
            preferences,
            pointer_ref,
            shadow_ref,
        ));
    }

    if let Some(confirmation) = &state.maintenance.confirmation {
        body = body.child(card(
            state,
            preferences,
            StatusTone::Accent,
            maintenance_confirmation_content(state, confirmation, true, preferences, kit),
        ));
    }
    if let Some(message) = load_view(
        &state.maintenance.receipt,
        "",
        || {
            receipt_placeholder(
                "maintenance-receipt-loading",
                "Waiting for maintenance receipt",
                preferences,
            )
        },
        kit,
    ) {
        body = body.child(message);
    }
    if let Some(unresolved) = unresolved_actor_reindex_banner(state, preferences, kit) {
        body = body.child(unresolved);
    }
    if let Some(message) = &state.maintenance.message {
        body = body.child(line(message.clone(), kit).role("status"));
    }
    let _ = layers;
    body
}

pub(crate) fn github_actor_csv_form(
    state: &State,
    blocked: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if !cfg!(any(test, feature = "native-github-dataset")) {
        return None;
    }
    let url = state.maintenance.github_csv_url.as_ref()?;
    let downloading = matches!(state.maintenance.upload, Load::Loading);
    Some(
        rune::col()
            .w_full()
            .gap(8.0)
            .child(
                TextInput::new(url)
                    .label("GitHub CSV URL")
                    .placeholder("https://raw.githubusercontent.com/…")
                    .width(None)
                    .disabled(downloading)
                    .on_edit(|state: &mut State| {
                        state
                            .maintenance
                            .github_csv_url
                            .as_mut()
                            .expect("GitHub URL is visible")
                    })
                    .on_change(|state: &mut State, _| state.github_actor_csv_edited())
                    .build(kit)
                    .key(maintenance::GITHUB_CSV_URL_KEY),
            )
            .child(
                rune::row()
                    .gap(8.0)
                    .flex_wrap()
                    .child(
                        ActionButton::new("Download & validate")
                            .key("maintenance-github-csv-validate")
                            .finish(MetalFinish::GoldCta)
                            .disabled(blocked || downloading || url.text.trim().is_empty())
                            .on_press(|state: &mut State| {
                                if let Some(url) = &state.maintenance.github_csv_url {
                                    state.download_github_dataset(
                                        DatasetKind::ActorCatalog,
                                        url.text.clone(),
                                    );
                                }
                            })
                            .build(kit, preferences, None),
                    )
                    .child(
                        ActionButton::new("Close")
                            .key("maintenance-github-csv-close")
                            .finish(MetalFinish::Gunmetal)
                            .on_press_tx(|state: &mut State, tx| {
                                state.maintenance.github_csv_url = None;
                                tx.focus(maintenance::GITHUB_CSV_KEY, tx.focus_visible());
                                tx.scroll_into_view(maintenance::GITHUB_CSV_KEY);
                            })
                            .build(kit, preferences, None),
                    ),
            ),
    )
}

pub(crate) fn csv_path_prompt(
    prompt: &crate::maintenance::CsvPathPrompt,
    preferences: ViewPreferences,
    kit: &Kit,
    pointer_ref: Option<&rune::Live<[f32; 2]>>,
) -> El {
    let field = TextInput::new(&prompt.input)
        .label("Local CSV path")
        .placeholder("/home/you/actors.csv")
        .width(None)
        .on_edit(|state: &mut State| {
            &mut state
                .maintenance
                .csv_path_prompt
                .as_mut()
                .expect("path prompt is open while its field is shown")
                .input
        })
        .on_key(|state: &mut State, event, tx| {
            if event.key != Key::Escape {
                return false;
            }
            if !tx.key_repeat() {
                state.cancel_csv_path_prompt(tx);
            }
            true
        })
        .on_submit(|state: &mut State, _| state.submit_csv_path())
        .build(kit)
        .key(maintenance::CSV_PATH_KEY);
    let mut column = rune::col()
        .gap(8.0)
        .key("maintenance-csv-path-prompt")
        .child(quiet(
            "Local CSV path. The file is read on this computer and checked before upload. The path is not sent to the backend.",
            kit,
        ))
        .child(field);
    if let Some(error) = &prompt.error {
        column = column.child(line(error.clone(), kit).role("alert"));
    }
    let mut actions = rune::row()
        .gap(8.0)
        .child(
            ActionButton::new("Use this CSV")
                .key("maintenance-csv-path-submit")
                .finish(MetalFinish::Fractured)
                .on_press(|state: &mut State| state.submit_csv_path())
                .build(kit, preferences, pointer_ref),
        )
        .child(
            ActionButton::new("Cancel")
                .key("maintenance-csv-path-cancel")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(State::cancel_csv_path_prompt)
                .build(kit, preferences, pointer_ref),
        );
    if cfg!(target_os = "linux") {
        let kind = prompt.kind;
        actions = actions.child(
            ActionButton::new("Browse…")
                .key("maintenance-csv-path-browse")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(move |state: &mut State, tx| state.choose_dataset(kind, tx))
                .build(kit, preferences, pointer_ref),
        );
    }
    column.child(actions)
}

pub(crate) fn maintenance_confirmation_content(
    state: &State,
    confirmation: &crate::maintenance::MaintenanceConfirmation,
    include_heading: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let busy = state.maintenance.busy() || matches!(state.maintenance.receipt, Load::Loading);
    let current = state.maintenance_confirmation_matches(confirmation);
    let blocked = if current {
        state.maintenance_confirmation_preflight(confirmation.operation)
    } else {
        Some("The backend context or selected dataset changed. Cancel and review again.".into())
    };
    let refreshing = state.readiness_pending() || state.configuration_read_pending();
    let is_reindex = confirmation.operation == MaintenanceOperation::ReindexActors;
    let confirm_label = if is_reindex {
        "Build index"
    } else {
        "Confirm operation"
    };
    let cancel_label = if is_reindex {
        "Cancel"
    } else {
        "Keep current backend state"
    };
    let mut content = rune::col()
        .gap(8.0)
        .key("maintenance-confirmation")
        .children(include_heading.then(|| {
            let title = if is_reindex {
                "Build actor search index".to_owned()
            } else {
                format!("Confirm {:?}", confirmation.operation)
            };
            heading(title, kit)
        }))
        .child(quiet(
            format!(
                "Gateway {} · Deployment {} · Shared backend catalog · Revision {}",
                truncate_id(&state.connection.origin.text, 48),
                truncate_id(&confirmation.context.deployment_id, 28),
                confirmation.configuration_revision
            ),
            kit,
        )
        .label(format!(
            "Gateway {} Deployment {} Shared backend catalog Configuration revision {}",
            state.connection.origin.text,
            confirmation.context.deployment_id,
            confirmation.configuration_revision
        )))
        .child(quiet(
            confirmation.dataset.as_ref().map_or_else(
                || {
                    if is_reindex {
                        "Builds the shared backend-wide actor search index from the seeded actor catalog."
                            .into()
                    } else {
                        "No dataset is required for this operation.".into()
                    }
                },
                |dataset| {
                    format!(
                        "Selected dataset {} · SHA-256 {}",
                        truncate_id(&dataset.id, 24),
                        truncate_id(&dataset.sha256, 20)
                    )
                },
            ),
            kit,
        ));
    if let Some(reason) = &blocked {
        content = content.child(line(reason.clone(), kit).role("status"));
    }
    if blocked.is_some() && current && !busy {
        content = content.child(
            ActionButton::new("Refresh checks")
                .key("maintenance-confirm-refresh")
                .icon(&icons::REFRESH)
                .finish(MetalFinish::Gunmetal)
                .busy(refreshing)
                .disabled(!state.connected() || refreshing)
                .on_press(|state: &mut State| state.refresh_page())
                .build(kit, preferences, pointer_ref),
        );
    }
    content.child(
        rune::row()
            .gap(8.0)
            .child(
                ActionButton::new(confirm_label)
                    .key("maintenance-confirm")
                    .icon(&icons::SHIELD_CHECK)
                    .finish(MetalFinish::FracturedConfirm)
                    .status(
                        if busy {
                            "Working…"
                        } else if blocked.is_some() {
                            "Blocked"
                        } else {
                            "Ready"
                        },
                        if busy {
                            StatusTone::Accent
                        } else if blocked.is_some() {
                            StatusTone::Warn
                        } else {
                            StatusTone::Ok
                        },
                    )
                    .busy(busy)
                    .disabled(busy || blocked.is_some())
                    .on_press(|state: &mut State| state.confirm_maintenance())
                    .build(kit, preferences, pointer_ref),
            )
            .child(
                ActionButton::new(cancel_label)
                    .key("maintenance-cancel")
                    .finish(MetalFinish::Gunmetal)
                    .on_press_tx(State::dismiss_maintenance_confirmation)
                    .build(kit, preferences, pointer_ref),
            ),
    )
}

pub(crate) fn actor_index_receipt_banner(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    if let Some(record) = state
        .maintenance
        .operation_job(MaintenanceOperation::ReindexActors)
    {
        let job_id = record.job_id.clone();
        let short_id = truncate_id(&job_id, 24);
        let (title, detail, tone) = match record.detail.as_ref() {
            Some(detail) if !crate::backend::job_is_active(&detail.job.state) => {
                let title = if detail.job.state == "completed" {
                    "Search index ready"
                } else {
                    detail.job.state.as_str()
                };
                (
                    title.to_owned(),
                    format!("Job {short_id}"),
                    state_tone(&detail.job.state),
                )
            }
            Some(detail) => (
                detail.job.state.clone(),
                format!("Job {short_id} · {}", detail.job.phase),
                state_tone(&detail.job.state),
            ),
            None => {
                let title = if record.reused {
                    "Already running"
                } else {
                    "Queued"
                };
                let detail = if record.reused {
                    format!("Job {short_id} is already active on the backend · Completion pending")
                } else {
                    format!("Accepted job {short_id} · Completion pending")
                };
                (title.to_owned(), detail, StatusTone::Ok)
            }
        };
        return Some(
            rune::col()
                .key("maintenance-accepted")
                .gap(8.0)
                .child(
                    ui_components::async_status_strip(
                        "maintenance-accepted-strip",
                        title.clone(),
                        detail,
                        false,
                        tone,
                        preferences,
                        kit,
                    )
                    .label(format!("{title}: Job {job_id}"))
                    .role("status"),
                )
                .child(
                    ActionButton::new("View job")
                        .key("maintenance-view-job")
                        .icon(&icons::JOBS)
                        .finish(MetalFinish::ObsidianPill)
                        .on_press(move |state: &mut State| state.open_job(&job_id))
                        .build(kit, preferences, pointer_ref),
                ),
        );
    }
    if let Load::Ready(receipt) = &state.maintenance.receipt {
        if receipt.operation != MaintenanceOperation::ReindexActors || receipt.already_completed {
            return None;
        }
        let title = if receipt.reused {
            "Already running"
        } else {
            "Queued"
        };
        let detail = if receipt.reused {
            format!(
                "Job {} is already active on the backend · Completion pending",
                truncate_id(&receipt.job_id, 24)
            )
        } else {
            format!(
                "Accepted job {} · Completion pending",
                truncate_id(&receipt.job_id, 24)
            )
        };
        let job_id = receipt.job_id.clone();
        return Some(
            rune::col()
                .key("maintenance-accepted")
                .gap(8.0)
                .child(
                    ui_components::async_status_strip(
                        "maintenance-accepted-strip",
                        title,
                        detail,
                        false,
                        StatusTone::Ok,
                        preferences,
                        kit,
                    )
                    .label(format!("{title}: Job {}", receipt.job_id))
                    .role("status"),
                )
                .child(
                    ActionButton::new("View job")
                        .key("maintenance-view-job")
                        .icon(&icons::JOBS)
                        .finish(MetalFinish::ObsidianPill)
                        .on_press(move |state: &mut State| state.open_job(&job_id))
                        .build(kit, preferences, pointer_ref),
                ),
        );
    }
    if let Some(association) = &state.maintenance.reindex_association {
        let job_id = association.job_id.clone();
        return Some(
            rune::col()
                .key("maintenance-accepted")
                .gap(8.0)
                .child(
                    ui_components::async_status_strip(
                        "maintenance-reconciled-strip",
                        "Already running",
                        format!(
                            "Recovered job {} for previous request",
                            truncate_id(&job_id, 24)
                        ),
                        false,
                        StatusTone::Ok,
                        preferences,
                        kit,
                    )
                    .label(format!("Recovered job {}", association.job_id))
                    .role("status"),
                )
                .child(
                    ActionButton::new("View job")
                        .key("maintenance-view-job")
                        .icon(&icons::JOBS)
                        .finish(MetalFinish::ObsidianPill)
                        .on_press(move |state: &mut State| state.open_job(&job_id))
                        .build(kit, preferences, pointer_ref),
                ),
        );
    }
    None
}

pub(crate) fn unresolved_actor_reindex_banner(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let pending = state.maintenance.pending_reindex.as_ref()?;
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let can_replay = state.pending_actor_reindex_matches_current() && !state.maintenance.busy();
    Some(card(
        state,
        preferences,
        StatusTone::Warn,
        rune::col()
            .gap(8.0)
            .key("reindex-unresolved-attempt")
            .child(heading("Actor index request unresolved", kit))
            .child(
                quiet(
                    format!(
                        "Request {} did not receive a confirmed receipt. Inspect request status before starting another build.",
                        truncate_id(&pending.request.request_id, 24)
                    ),
                    kit,
                )
                .label(format!(
                    "Unresolved actor index request {}",
                    pending.request.request_id
                )),
            )
            .child(
                rune::row()
                    .gap(8.0)
                    .child(
                        ActionButton::new("Check request")
                            .key("reindex-check-request")
                            .icon(&icons::REFRESH)
                            .finish(MetalFinish::GoldCta)
                            .disabled(state.maintenance.busy())
                            .on_press(|state: &mut State| state.reconcile_actor_reindex())
                            .build(kit, preferences, pointer_ref),
                    )
                    .child(
                        ActionButton::new("Retry exact request")
                            .key("reindex-retry-exact")
                            .finish(MetalFinish::Gunmetal)
                            .disabled(!can_replay)
                            .on_press(|state: &mut State| state.retry_pending_actor_reindex())
                            .build(kit, preferences, pointer_ref),
                    )
                    .child(
                        ActionButton::new("Clear stale attempt")
                            .key("reindex-clear-stale")
                            .finish(MetalFinish::ObsidianPill)
                            .disabled(state.maintenance.busy())
                            .on_press(|state: &mut State| state.clear_pending_actor_reindex())
                            .build(kit, preferences, pointer_ref),
                    ),
            ),
    ))
}

/// The one footer under the Jobs list: a count, then a single local control for continuous
/// loading. Rows, selection and scroll position stay put while it changes.
fn jobs_tail(
    state: &State,
    loaded: usize,
    kit: &Kit,
    preferences: ViewPreferences,
    pointer_ref: Option<&rune::Live<[f32; 2]>>,
) -> El {
    let jobs = &state.scoped_jobs;
    let more = |label: &'static str| {
        ActionButton::new(label)
            .key("jobs-load-more")
            .finish(MetalFinish::ObsidianPill)
            .on_press(|state: &mut State| state.request_jobs(crate::jobs_query::JobsEvent::More))
    };
    let mut footer = rune::row()
        .key("jobs-tail")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(quiet(
            format!(
                "{loaded} {}",
                if loaded == 1 {
                    "job loaded"
                } else {
                    "jobs loaded"
                }
            ),
            kit,
        ));
    if jobs.loading_more() {
        footer = footer.child(
            more("Loading more")
                .busy(true)
                .build(kit, preferences, pointer_ref),
        );
    } else if let Some(reason) = jobs.tail_error() {
        footer = footer
            .child(ui_components::status_pill(
                "Could not load more",
                None,
                StatusTone::Warn,
                kit,
            ))
            .child(more("Retry").build(kit, preferences, pointer_ref))
            .child(quiet(reason.to_owned(), kit));
    } else if jobs.can_load_more() {
        footer = footer.child(more("Load more").build(kit, preferences, pointer_ref));
        // A narrow local search must not silently walk every server page.
        if state.backend.jobs_filter.active() {
            return footer;
        }
        footer = footer
            // A one-pixel sentinel, new for every loaded count: when it comes on screen the next
            // segment loads, and a segment that leaves it on screen loads another.
            .child(
                rune::el()
                    .key(format!("jobs-near-end-{loaded}"))
                    .size(1.0, 1.0)
                    .a11y_hidden()
                    .on_visible(|state: &mut State, on_screen, _| state.jobs_near_end(on_screen)),
            );
    } else if jobs.at_bound() {
        footer = footer.child(quiet(
            "Showing the newest jobs. Older jobs may be outside this view.",
            kit,
        ));
    }
    footer
}

#[cfg(test)]
mod workflow_tests {
    use fleetworks_contracts::context::Permission;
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
    use crate::backend::AccountMetadata;
    use crate::backend::ProfileSnapshot;
    use crate::backend::ReadKind;
    use crate::backend::ToolCatalog;
    use crate::backend::ToolCredentialMetadata;
    use crate::backend::ToolDefinition;
    use crate::configuration::ConfigurationAction;
    use crate::configuration::ConfigurationChange;

    use super::AVATAR_DESCRIPTION_LIMIT;
    use super::ROLE_EDITOR_BACK;

    const TOOL_NAME: &str = "Fixture News Intake and Source Verification Tool";

    fn tool_vault_fixture(page: Page) -> State {
        let mut state = crate::tests::registered_fixture();
        state.page = page;
        state.backend.profile = Load::Ready(ProfileSnapshot {
            configuration_revision: 1,
            configuration_format: 4,
            accounts: Vec::new(),
            tool_credentials: vec![
                ToolCredentialMetadata {
                    provider: "newsdata".into(),
                    primary_present: true,
                    fallback_present: true,
                },
                ToolCredentialMetadata {
                    provider: "gnews".into(),
                    primary_present: false,
                    fallback_present: false,
                },
            ],
            setup_required: false,
            portable_schema_version: 4,
        });
        state.backend.tools = Load::Ready(ToolCatalog {
            tools: vec![
                ToolDefinition {
                    id: "fixture".into(),
                    name: TOOL_NAME.into(),
                    category: "News".into(),
                    description: "Find résumés and sources. ".repeat(6),
                    inputs: Vec::new(),
                    restrictions: "Synthetic data only".into(),
                    timeout_seconds: 1,
                },
                ToolDefinition {
                    id: "other".into(),
                    name: "Other tool".into(),
                    category: "Sources".into(),
                    description: "Synthetic tool".into(),
                    inputs: Vec::new(),
                    restrictions: String::new(),
                    timeout_seconds: 1,
                },
            ],
        });
        state
    }

    fn render(state: State, size: (f32, f32)) -> Runtime<State> {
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
        runtime
    }

    fn click(runtime: &mut Runtime<State>, key: &str) {
        runtime.update(|_, tx| tx.scroll_into_view(key));
        runtime.frame(1.0 / 60.0);
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("missing production control {key}"));
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
    }

    fn configuration_writes(runtime: &Runtime<State>, action: ConfigurationAction) -> usize {
        runtime
            .state
            .intents
            .iter()
            .filter(|intent| **intent == Intent::Configuration { action })
            .count()
    }

    #[test]
    fn catalog_errors_keep_loaded_results_and_retry_only_the_failed_read() {
        for (page, kind, item) in [
            (Page::Tools, ReadKind::Tools, "tool-fixture"),
            (Page::Vault, ReadKind::Profile, "tool-key-open-newsdata"),
            (
                Page::Models,
                ReadKind::Models,
                "model-role-edit-brain_summary",
            ),
        ] {
            let mut state = if page == Page::Models {
                model_assignment_fixture()
            } else {
                tool_vault_fixture(page)
            };
            state.backend.revisions.insert(kind, 1);
            state.complete_backend_read(kind, 1, Err("Synthetic refresh failure".into()));
            let mut runtime = render(state, (640.0, 480.0));
            assert!(runtime.find(item).is_some(), "{page:?} keeps its catalog");
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Showing last loaded results"), "{page:?}");
            assert!(tree.contains("Synthetic refresh failure"), "{page:?}");
            runtime.state.intents.clear();
            click(&mut runtime, "catalog-retry");
            assert_eq!(runtime.state.intents, [Intent::BackendRead { kind }]);

            runtime.update(|state, _| {
                state
                    .backend
                    .failed(kind, "Synthetic first-read failure".into());
                state.intents.clear();
            });
            runtime.frame(2.0 / 60.0);
            let tree = runtime.accessibility_json().to_string();
            assert!(runtime.find(item).is_none(), "{page:?}");
            assert!(tree.contains("Could not load data"), "{page:?}");
            assert!(tree.contains("Synthetic first-read failure"), "{page:?}");
            click(&mut runtime, "catalog-retry");
            assert_eq!(runtime.state.intents, [Intent::BackendRead { kind }]);
        }
    }

    #[test]
    fn analysis_job_action_labels_the_result_it_opens() {
        const ACTION: &str = "analysis-job-findings";
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_analysis_fixture("jobs-running"));
        let mut runtime = render(state, (640.0, 480.0));
        let label = |runtime: &Runtime<State>| {
            runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(ACTION) && !element.exiting)
                .and_then(|element| element.label)
        };
        assert_eq!(label(&runtime).as_deref(), Some("View analysis run"));

        runtime.update(|state, _| {
            let Load::Ready(detail) = &mut state.backend.detail else {
                panic!("fixture must have an analysis job");
            };
            detail.job.state = "completed".into();
        });
        runtime.frame(0.25);
        assert_eq!(label(&runtime).as_deref(), Some("View findings"));
    }

    #[test]
    fn jobs_loaded_filter_matches_visible_fields_and_clears_with_activity() {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Jobs;
        let job = serde_json::from_value(serde_json::json!({
            "id": "restricted-row",
            "app": "synthetic-source",
            "title": "Synthetic brief",
            "operation": "focus_brief",
            "state": "running",
            "phase": "restricted-detail",
            "error_summary": "",
            "private_details_available": false,
            "activity_actions_available": false,
            "status_only": true
        }))
        .unwrap();
        state.backend.jobs = Load::Ready(crate::backend::ActivityJobs {
            rows: vec![job],
            activity_scope: fleetworks_contracts::context::ActivityScope::for_workstation(
                state.registration.context.as_ref().unwrap(),
            ),
            relation_counts_available: false,
            activity_actions_available: false,
        });
        state.backend.jobs_filter.search = rune::TextEdit::new("restricted-detail");
        let mut runtime = render(state, (640.0, 480.0));
        assert!(runtime.find("activity-job-restricted-row").is_none());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("jobs-loaded-search") && element.visible[3] > 0.0
        }));
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(r#""name":"Search loaded jobs by name or app""#));
        assert!(tree.contains("No loaded jobs match these filters."));
        runtime.update(|state, _| {
            state.backend.jobs_filter.search = rune::TextEdit::new("SYNTHETIC-SOURCE");
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("activity-job-restricted-row").is_some());
        click(&mut runtime, "jobs-loaded-running");
        assert_eq!(runtime.state.backend.jobs_filter.group, Some("Running"));
        runtime.update(|state, _| state.backend.invalidate_activity());
        assert!(!runtime.state.backend.jobs_filter.active());
    }

    #[test]
    fn job_progress_matches_assistant_and_omits_invalid_percentages() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_analysis_fixture("jobs-running"));
        let Load::Ready(detail) = &mut state.backend.detail else {
            panic!("fixture must have an analysis job");
        };
        detail.job.progress_done = Some(1024);
        detail.job.progress_total = Some(8192);
        let mut runtime = render(state, (640.0, 480.0));
        let text = |runtime: &Runtime<State>, expected: &str| {
            runtime.elements().iter().any(|element| {
                !element.exiting
                    && element
                        .text
                        .as_deref()
                        .is_some_and(|text| text.contains(expected))
            })
        };
        assert!(text(&runtime, "1024 / 8192 (12%)"));

        for (done, total, expected) in [
            (8191, 8192, "8191 / 8192 (99%)"),
            (8193, 8192, "8193 processed"),
        ] {
            runtime.update(|state, _| {
                let Load::Ready(detail) = &mut state.backend.detail else {
                    panic!("fixture must have an analysis job");
                };
                detail.job.progress_done = Some(done);
                detail.job.progress_total = Some(total);
            });
            runtime.frame(0.5);
            assert!(text(&runtime, expected));
        }
        assert!(!text(&runtime, "8193 / 8192 ("));
    }

    #[test]
    fn run_monitor_shows_recorded_progress_only_for_private_job_details() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.page = Page::Jobs;
            state.backend.selected_job = Some("fixture-monitor-job".into());
            state.backend.detail = Load::Ready(
                serde_json::from_value(serde_json::json!({
                    "job": {
                        "id": "fixture-monitor-job",
                        "app": "intel",
                        "title": "Synthetic brief",
                        "operation": "focus_brief",
                        "state": "running",
                        "phase": "Preparing claims",
                        "active_since": "2026-11-12T12:00:00Z",
                        "error_summary": "",
                        "private_details_available": true,
                        "activity_actions_available": false,
                        "status_only": false
                    },
                    "stages": [{ "operation": "claims", "state": "running" }],
                    "private_details_available": true,
                    "activity_actions_available": false
                }))
                .expect("synthetic job detail"),
            );
            let mut runtime = render(state, size);
            assert!(runtime.find("run-monitor-stage-claims").is_some());
            assert!(runtime.find("job-execution-activity").is_some());
            assert!(runtime.find("run-monitor-logs").is_some());
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Active since"));
            assert!(!tree.contains("Finished"));

            runtime.update(|state, _| {
                let Load::Ready(detail) = &mut state.backend.detail else {
                    panic!("fixture detail should remain loaded");
                };
                detail.job.status_only = true;
            });
            runtime.frame(2.0 / 60.0);
            assert!(runtime.find("run-monitor-stage-claims").is_none());
            assert!(runtime.find("job-execution-activity").is_none());
            assert!(runtime.find("run-monitor-logs").is_none());
        }
    }

    #[test]
    fn tool_box_filters_cards_with_full_names_and_bounded_previews() {
        for size in [(640.0, 480.0), (1440.0, 860.0)] {
            let mut runtime = render(tool_vault_fixture(Page::Tools), size);

            assert!(runtime.find("tool-fixture").is_some());
            assert!(runtime.find("tool-other").is_some());
            assert!(runtime.find("tool-key-open-newsdata").is_none());
            let elements = runtime.elements();
            let displayed = |key| {
                elements
                    .iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .and_then(|element| element.text.as_deref())
                    .expect("rendered catalog text")
            };
            assert_eq!(displayed("tool-fixture-name"), TOOL_NAME);
            let preview = displayed("tool-fixture-description");
            assert!(preview.starts_with("Find résumés"));
            assert!(preview.ends_with("..."));
            assert!(preview.chars().count() <= AVATAR_DESCRIPTION_LIMIT);
            assert_eq!(displayed("tool-other-description"), "Synthetic tool");
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Synthetic data only"));

            click(&mut runtime, "tool-search/value/input");
            runtime.paste("vErIfIcAtIoN");
            runtime.frame(1.0 / 60.0);
            assert!(runtime.find("tool-fixture").is_some());
            assert!(runtime.find("tool-other").is_none());
        }
    }

    #[test]
    fn vault_filters_provider_keys_and_opens_the_selected_editor() {
        for size in [(640.0, 480.0), (1440.0, 860.0)] {
            let mut runtime = render(tool_vault_fixture(Page::Vault), size);
            assert!(runtime.find("tool-fixture").is_none());
            assert!(runtime.find("tool-key-open-newsdata").is_some());
            assert!(runtime.find("tool-key-open-gnews").is_some());

            click(&mut runtime, "vault-search/value/input");
            runtime.paste("NEWSdata");
            runtime.frame(1.0 / 60.0);
            assert!(runtime.find("tool-key-open-gnews").is_none());
            click(&mut runtime, "tool-key-open-newsdata");
            assert!(runtime.state.tool_key_dialog);
            assert_eq!(runtime.state.configuration.tool_provider.text, "newsdata");
            assert!(runtime.find("tool-key-primary").is_some());
            assert!(runtime.find("tool-key-fallback").is_some());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("tool-credentials-preview")
                    && element.visible == element.rect
            }));
        }
    }

    #[test]
    fn vault_key_avatars_require_configuration_permission() {
        let mut state = tool_vault_fixture(Page::Vault);
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .permissions
            .retain(|permission| *permission != Permission::ManageConfiguration);
        let mut runtime = render(state, (640.0, 480.0));
        click(&mut runtime, "tool-key-open-newsdata");
        assert!(!runtime.state.tool_key_dialog);
        assert!(runtime.state.configuration.tool_provider.text.is_empty());
    }

    #[test]
    fn vault_retry_preserves_the_open_masked_key_draft() {
        const DRAFT: &str = "synthetic-primary-rotation";
        let mut runtime = render(tool_vault_fixture(Page::Vault), (640.0, 480.0));
        click(&mut runtime, "tool-key-open-newsdata");
        click(&mut runtime, "tool-key-primary/value/input");
        runtime.paste(DRAFT);
        runtime.frame(1.0 / 60.0);
        runtime.update(|state, _| {
            state.backend.revisions.insert(ReadKind::Profile, 1);
            state.complete_backend_read(
                ReadKind::Profile,
                1,
                Err("Synthetic refresh failure".into()),
            );
            state.intents.clear();
        });
        runtime.frame(2.0 / 60.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Showing last loaded results"));
        assert!(!tree.contains(DRAFT));
        click(&mut runtime, "catalog-retry");
        assert!(runtime.state.tool_key_dialog);
        assert_eq!(runtime.state.configuration.tool_primary.text, DRAFT);
        assert_eq!(
            runtime.state.intents,
            [Intent::BackendRead {
                kind: ReadKind::Profile,
            }]
        );
    }

    #[test]
    fn vault_reviews_explicit_key_slot_changes_before_sending() {
        const DRAFT: &str = "synthetic-primary-rotation";
        let mut runtime = render(tool_vault_fixture(Page::Vault), (640.0, 480.0));
        let action = ConfigurationAction::ToolCredentials;
        click(&mut runtime, "tool-key-open-newsdata");
        click(&mut runtime, "tool-key-primary/value/input");
        runtime.paste(DRAFT);
        runtime.frame(1.0 / 60.0);
        click(&mut runtime, "tool-key-clear-fallback/switch");
        click(&mut runtime, "tool-credentials-preview");
        let confirmation = runtime.state.configuration.confirmation.as_ref().unwrap();
        let ConfigurationChange::ToolCredentials(change) = &confirmation.change else {
            panic!("tool key slot change")
        };
        assert_eq!(change.provider, "newsdata");
        assert_eq!(change.expected_revision, 1);
        assert!(change.primary.as_deref() == Some(DRAFT));
        assert!(change.fallback.as_deref() == Some(""));
        assert!(!runtime.accessibility_json().to_string().contains(DRAFT));
        assert_eq!(configuration_writes(&runtime, action), 0);

        click(&mut runtime, "configuration-cancel");
        assert!(runtime.state.configuration.confirmation.is_none());
        assert_eq!(configuration_writes(&runtime, action), 0);
        click(&mut runtime, "tool-credentials-preview");
        click(&mut runtime, "configuration-confirm");
        assert_eq!(configuration_writes(&runtime, action), 1);
    }

    fn model_assignment_fixture() -> State {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Models;
        state.backend.models = Load::Ready(
            serde_json::from_value(serde_json::json!({
                "configuration_revision": 7,
                "roles": ["brain_summary", "atlas_analyst", "atlas_evaluator", "recon_agent"],
                "defaults": {"brain_summary": {
                    "provider": "local", "model": "model-a", "account": "saved",
                    "fallbacks": [
                        {"provider":"local", "model":"model-c", "account":"saved"},
                        {"provider":"local", "model":"model-d", "account":"saved"}
                    ]
                }},
                "catalog": [
                    {"provider":"local", "model":"model-a", "account":"saved", "efforts":[]},
                    {"provider":"local", "model":"model-b", "account":"saved", "efforts":["high"]},
                    {"provider":"local", "model":"model-c", "account":"saved", "efforts":[]},
                    {"provider":"local", "model":"model-d", "account":"saved", "efforts":[]}
                ]
            }))
            .unwrap(),
        );
        state
    }

    #[test]
    fn role_avatars_open_the_editor_and_restore_keyboard_focus() {
        const TRIGGER: &str = "model-role-edit-brain_summary";
        for (size, activate, dismiss) in [
            ((640.0, 480.0), Key::Enter, Key::Enter),
            ((1280.0, 800.0), Key::Text(" ".into()), Key::Escape),
        ] {
            let mut runtime = render(model_assignment_fixture(), size);
            assert!(runtime.find("model-role-grid").is_some());
            let grid = runtime.accessibility_json().to_string();
            assert!(grid.contains("Edit assignment for atlas_analyst"));
            assert!(grid.contains("local / saved · model-a"));

            runtime.update(|_, tx| {
                tx.scroll_into_view(TRIGGER);
                tx.focus(TRIGGER, true);
            });
            runtime.frame(2.0 / 60.0);
            assert!(runtime
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(TRIGGER) && element.focused }));
            runtime.key(KeyEvent {
                key: activate,
                mods: Mods::default(),
            });
            runtime.frame(3.0 / 60.0);
            assert_eq!(runtime.state.configuration.role.text, "brain_summary");
            assert!(runtime.find("model-role-grid").is_none());
            assert!(runtime.find("model-primary-provider-trigger").is_some());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(ROLE_EDITOR_BACK) && element.focused
            }));

            runtime.key(KeyEvent {
                key: dismiss,
                mods: Mods::default(),
            });
            runtime.frame(4.0 / 60.0);
            assert!(runtime.state.configuration.role.text.is_empty());
            assert!(runtime.find("model-role-grid").is_some());
            assert!(runtime
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(TRIGGER) && element.focused }));
            assert_eq!(
                configuration_writes(&runtime, ConfigurationAction::ModelRole),
                0
            );
        }
    }

    #[test]
    fn unconfigured_role_shows_the_provider_picker_label() {
        let mut runtime = render(model_assignment_fixture(), (640.0, 480.0));
        runtime.update(|_, tx| tx.scroll_into_view("model-role-edit-recon_agent"));
        runtime.frame(0.1);
        click(&mut runtime, "model-role-edit-recon_agent");
        assert!(runtime.elements().iter().any(|element| {
            element
                .path
                .ends_with("model-primary-provider-trigger/value")
                && element.text.as_deref() == Some("Provider")
        }));
    }

    #[test]
    fn model_assignment_reviews_a_catalog_selection_and_ordered_fallbacks() {
        let mut runtime = render(model_assignment_fixture(), (1280.0, 800.0));
        let action = ConfigurationAction::ModelRole;
        click(&mut runtime, "model-role-edit-brain_summary");
        click(&mut runtime, "model-primary-model-trigger");
        click(&mut runtime, "option1");
        click(&mut runtime, "model-reasoning-variant-trigger");
        click(&mut runtime, "option1");
        click(&mut runtime, "fallback-up-1");
        click(&mut runtime, "model-preview");
        let confirmation = runtime.state.configuration.confirmation.as_ref().unwrap();
        let ConfigurationChange::ModelRole(change) = &confirmation.change else {
            panic!("model assignment change")
        };
        assert_eq!(change.expected_revision, 7);
        assert_eq!(change.primary.as_ref().unwrap().model, "model-b");
        assert_eq!(
            change
                .fallbacks
                .iter()
                .map(|route| route.model.as_str())
                .collect::<Vec<_>>(),
            ["model-d", "model-c"]
        );
        assert_eq!(
            change.variant_updates.get("brain_summary|local|model-b"),
            Some(&Some("high".into()))
        );
        assert_eq!(configuration_writes(&runtime, action), 0);
        click(&mut runtime, "configuration-confirm");
        assert_eq!(configuration_writes(&runtime, action), 1);
    }

    #[test]
    fn model_account_drafts_preserve_saved_keys_until_explicit_clear() {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Models;
        state.backend.profile = Load::Ready(ProfileSnapshot {
            configuration_revision: 2,
            configuration_format: 4,
            accounts: vec![AccountMetadata {
                id: "synthetic-account".into(),
                provider: "local".into(),
                base_url: "http://127.0.0.1:11434".into(),
                model: "synthetic-model".into(),
                has_api_key: true,
                credential_reference: "account:synthetic-account".into(),
            }],
            tool_credentials: Vec::new(),
            setup_required: false,
            portable_schema_version: 4,
        });
        state.edit_provider_account("synthetic-account");
        state.preview_provider_account();
        let mut runtime = render(state, (1280.0, 800.0));
        let action = ConfigurationAction::ProviderAccount;
        assert!(runtime.find("configuration-confirm").is_none());
        let confirmation = runtime.state.configuration.confirmation.as_ref().unwrap();
        let ConfigurationChange::Account(change) = &confirmation.change else {
            panic!("provider account change")
        };
        assert!(change.api_key.is_none());
        runtime.state.configuration.preserve_account_key = false;
        runtime.state.configuration_edited();
        runtime.state.preview_provider_account();
        let confirmation = runtime.state.configuration.confirmation.as_ref().unwrap();
        let ConfigurationChange::Account(change) = &confirmation.change else {
            panic!("explicit provider key removal")
        };
        assert_eq!(change.account_id, "synthetic-account");
        assert_eq!(change.expected_revision, 2);
        assert!(change.api_key.as_deref() == Some(""));
        assert_eq!(configuration_writes(&runtime, action), 0);
        runtime.state.confirm_configuration();
        assert_eq!(configuration_writes(&runtime, action), 1);
    }
}
