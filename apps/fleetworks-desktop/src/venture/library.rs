//! Applications, product details and package progress. One vertical scroll owner per pane.

mod chrome;
mod home;

use fleetworks_launch::{Action, Product};
use fleetworks_ui::shell::{self, Destination};
use fleetworks_ui::{button, ViewPreferences};
use fleetworks_updater::Operation;
use rune::{Cx, El, Tx};
use rune_kit::Kit;

use super::{name, App, Drawer, Tab};
use crate::app::State;
use crate::workspace_navigation::WorkspaceRoute;
use crate::{icons, material, theme, views};

fn emblem(product: Product) -> &'static rune::Icon {
    match product {
        Product::Bbk => &icons::BBK,
        Product::Vigil => &icons::WATCH,
        Product::Venture => &icons::WORKSTATION,
    }
}

fn summary(product: Product, bundled: bool) -> &'static str {
    match product {
        Product::Bbk => "Play Classic offline with a friend or a local opponent. Review each turn in BBK Studio.",
        Product::Vigil if bundled => "Open offline. Live activity requires a registered Embedded workstation.",
        Product::Vigil => "Review activity, investigate warnings and replay retained checks in Vigil Studio.",
        Product::Venture => "Manage your applications and workstation.",
    }
}

pub(super) fn open_hub(state: &mut State, product: Product, tx: &mut Tx) {
    state.venture.review_packs = false;
    state.venture.featured = Some(product);
    state.venture.tab = Tab::Apps;
    state.venture.hub = Some(product);
    state.venture.confirm = None;
    tx.scroll_to("venture-main", 0.0, 0.0);
    tx.focus("venture-back", tx.by_keys() || tx.focus_visible());
}

fn primary_label(app: &App) -> &'static str {
    if matches!(
        app.busy,
        Some(Operation::Install | Operation::Update | Operation::Repair | Operation::Uninstall)
    ) {
        "Working…"
    } else if app.opening {
        "Opening…"
    } else if app.launch_error && app.installed {
        "Retry launch"
    } else if app.installed {
        if app.ready {
            "Focus"
        } else {
            "Launch"
        }
    } else if app.busy.is_some() {
        "Checking…"
    } else if app.failed.is_some() {
        "Retry"
    } else {
        "Install"
    }
}

fn activate(state: &mut State, product: Product, tx: &mut Tx) {
    state.venture.featured = Some(product);
    let app = state.venture.app(product);
    if app.busy.is_some() && app.busy != Some(Operation::Refresh) {
        return;
    }
    if app.installed {
        let (action, record) = app.intent.clone().unwrap_or((Action::Open, None));
        state.launch_app(product, action, record);
    } else if state.venture.bundled || state.venture.hub == Some(product) {
        let op = if app.status.available.is_some() {
            Operation::Install
        } else {
            Operation::Refresh
        };
        state.app_operation(product, op);
    } else {
        open_hub(state, product, tx);
    }
}

fn primary(state: &State, product: Product, kit: &Kit) -> El {
    let label = primary_label(state.venture.app(product));
    button::<State>(
        &format!("primary-{}", name(product)),
        label,
        kit,
        move |state, tx| activate(state, product, tx),
    )
    .description(format!("{label} {}", name(product)))
}

fn status(app: &App) -> String {
    if app.opening {
        return "Waiting for the application…".into();
    }
    if app.launch_error {
        return "Launch failed. Check the installation or open Diagnostics.".into();
    }
    if app.paused {
        return "Paused".into();
    }
    if let Some(remedy) = app.remedy {
        return remedy.into();
    }
    if app.failed.is_some() {
        return if app.failed == Some(Operation::Refresh) {
            "Catalog unavailable • New installs disabled".into()
        } else {
            "Operation failed • Check storage and compatibility before retrying".into()
        };
    }
    if app.busy == Some(Operation::Refresh) {
        return "Checking availability…".into();
    }
    if app.ready && app.busy.is_none() {
        return "Running".into();
    }
    if !app.status.message.is_empty() {
        return app.status.message.clone();
    }
    if app.installed {
        return "Installed".into();
    }
    if app.status.available.is_some() {
        "Available".into()
    } else {
        "No verified package available".into()
    }
}

fn operation(product: Product, op: Operation, label: &str, kit: &Kit) -> El {
    button::<State>(
        &format!("{}-{op:?}", name(product)),
        label,
        kit,
        move |state, _| state.app_operation(product, op),
    )
}

fn hub(state: &State, product: Product, kit: &Kit, prefs: ViewPreferences) -> El {
    let app = state.venture.app(product);
    let title = name(product);
    let status_text = status(app);
    let packages = &app.status;
    let current =
        packages
            .installed
            .as_deref()
            .unwrap_or(if app.installed { "Development" } else { "None" });
    let available = packages.available.as_deref().unwrap_or("Unavailable");
    let permissions = if product == Product::Bbk {
        "Local saves only. No workstation, model download or network connection required to play."
    } else if state.venture.bundled {
        "Embedded and Assistant are bundled. Collection stays off until you connect a compatible Embedded workstation and confirm Start Vigil."
    } else {
        "Requires registration for activity access. Collection stays off until you select Start Vigil and confirm scope."
    };
    let mut body = rune::col()
        .gap(14.0)
        .child(
            button::<State>("venture-back", "All applications", kit, move |state, tx| {
                state.venture.hub = None;
                state.venture.confirm = None;
                tx.focus(format!("details-{title}"), true);
            })
            .self_start(),
        )
        .child(
            rune::row()
                .gap(12.0)
                .center_y()
                .child(rune::icon(emblem(product), 32.0).color(theme::hex(
                    if product == Product::Bbk {
                        theme::MOLTEN_ACCENT
                    } else {
                        theme::ACCENT
                    },
                )))
                .child(views::task_heading(title, kit)),
        )
        .child(views::line(summary(product, state.venture.bundled), kit))
        .child(views::heading(status_text, kit))
        .child(
            views::quiet(
                format!(
                    "Installed {current}    •    Available {available}    •    {} / {}",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
                kit,
            )
            .wrap_anywhere(),
        );
    if packages.available.is_some() {
        let source = if state.venture.bundled {
            "Included with this Nightly".to_owned()
        } else {
            format!(
                "Download {:.1} MiB",
                packages.download_bytes as f64 / 1048576.0
            )
        };
        body = body.child(views::line(
            format!(
                "{source}    •    Peak storage {:.1} MiB",
                packages.peak_bytes as f64 / 1048576.0
            ),
            kit,
        ));
    }
    body = body.child(views::quiet(permissions, kit)).child(
        rune::row()
            .gap(8.0)
            .child(primary(state, product, kit))
            .children(app.installed.then(|| {
                button::<State>("venture-studio", "Open Studio", kit, move |state, _| {
                    state.launch_app(product, Action::Studio, None)
                })
            }))
            .child(button::<State>(
                "venture-product-settings",
                "Settings",
                kit,
                move |state, _| state.open_product_settings(product),
            )),
    );
    if app.launch_error {
        body = body.child(
            button::<State>("venture-diagnostics", "Diagnostics", kit, |state, _| {
                state.open_computer_settings()
            })
            .self_start(),
        );
    }
    if app.installed && app.busy.is_none() {
        body = body.child(
            rune::row()
                .gap(8.0)
                .children(
                    (packages.staged.is_none() && packages.update_available()).then(|| {
                        operation(
                            product,
                            Operation::Update,
                            if state.venture.bundled {
                                "Download update"
                            } else {
                                "Update"
                            },
                            kit,
                        )
                    }),
                )
                .child(operation(product, Operation::Repair, "Repair", kit))
                .children(
                    (!state.venture.bundled)
                        .then(|| operation(product, Operation::Rollback, "Roll back", kit)),
                )
                .child(button::<State>(
                    "venture-remove",
                    "Remove",
                    kit,
                    |state, tx| {
                        state.venture.review_packs = false;
                        state.venture.confirm = Some(Operation::Uninstall);
                        tx.focus("venture-keep", true);
                        tx.scroll_into_view("venture-removal");
                    },
                )),
        );
        if state.venture.confirm == Some(Operation::Uninstall) {
            body = body.child(rune::col().key("venture-removal").gap(8.0)
                .child(views::line(format!("Remove {title} software? Your preferences, history and saves will remain."), kit))
                .child(rune::row().gap(8.0)
                    .child(button::<State>("venture-keep", "Keep installed", kit, |state, tx| {
                        state.venture.confirm = None;
                        tx.focus("venture-remove", true);
                    }))
                    .child(button::<State>("venture-confirm-remove", "Remove software", kit, move |state, _| {
                        state.venture.confirm = None;
                        state.app_operation(product, Operation::Uninstall);
                    }))));
        }
    }
    if product == Product::Bbk && app.installed && state.connected() {
        let rollback = app.migrated;
        body = body.child(views::heading("Save management", kit))
            .child(views::quiet("Keep the original records during migration. Close BBK before changing the owner of your saves.", kit))
            .child(button::<State>("venture-migrate", if rollback { "Return saves to workstation" } else { "Migrate workstation saves" }, kit,
                move |state, _| state.migrate_bbk(rollback)).self_start())
            .children(state.venture.migration_status.as_ref().map(|status| views::quiet(status.clone(), kit)));
    }
    if !packages.notes.is_empty() {
        body = body
            .child(views::heading("Release notes", kit))
            .child(views::line(packages.notes.clone(), kit).wrap_anywhere());
    }
    material::glass_panel(body.padding(20.0), prefs)
}

fn downloads(state: &State, kit: &Kit, prefs: ViewPreferences) -> El {
    let mut list = rune::col()
        .gap(12.0)
        .padding(16.0)
        .child(views::heading("Downloads", kit))
        .child(views::quiet(
            state
                .venture
                .preferences
                .channel
                .as_deref()
                .map(|channel| format!("Release channel · {channel}"))
                .unwrap_or_else(|| "Release channel unavailable".into()),
            kit,
        ));
    for product in [Product::Venture, Product::Bbk, Product::Vigil] {
        let app = state.venture.app(product);
        let core = product == Product::Venture;
        let title = if core {
            "Venture + Workstation"
        } else {
            name(product)
        };
        let installed = app.status.installed.as_deref().or(if core {
            option_env!("FLEETWORKS_PACK_VERSION")
        } else {
            None
        });
        let mut row = rune::col()
            .gap(6.0)
            .child(views::heading(title, kit))
            .children(core.then(|| {
                views::quiet(
                    "Shared core package for the Venture shell and Workstation.",
                    kit,
                )
            }))
            .children(installed.map(|version| views::quiet(format!("Installed {version}"), kit)))
            .children(
                app.status
                    .available
                    .as_deref()
                    .map(|version| views::quiet(format!("Available {version}"), kit)),
            )
            .children(
                app.status
                    .staged
                    .is_none()
                    .then(|| views::quiet(status(app), kit)),
            );
        if let Some(version) = &app.status.bundled_version {
            row = row.child(views::quiet(
                format!("Included with this installer · {version}"),
                kit,
            ));
        }
        if app.status.download_bytes > 0 {
            row = row.child(views::quiet(
                format!(
                    "{} bytes to download · {} bytes of working storage",
                    app.status.download_bytes, app.status.peak_bytes,
                ),
                kit,
            ));
        }
        if !app.status.notes.is_empty() {
            row = row.child(views::quiet(&app.status.notes, kit));
        }
        let refreshed = i64::try_from(app.status.refreshed_at)
            .ok()
            .filter(|epoch| *epoch > 0)
            .and_then(|epoch| chrono::DateTime::from_timestamp(epoch, 0));
        if let Some(time) = refreshed {
            row = row.child(views::quiet(
                format!("Checked {}", time.format("%d %b, %H:%M UTC")),
                kit,
            ));
        }
        if app.paused {
            row = row.child(
                rune::row()
                    .gap(6.0)
                    .child(operation(product, Operation::Resume, "Resume", kit))
                    .child(operation(product, Operation::Cancel, "Cancel", kit)),
            );
        } else if matches!(
            app.busy,
            Some(Operation::Install | Operation::Update | Operation::Resume | Operation::Repair)
        ) {
            let progress = (app.status.fraction.clamp(0.0, 1.0) * 100.0) as u64;
            row = row
                .children(fleetworks_ui::chart::share_bar(
                    &format!("{}-progress", name(product)),
                    "Download",
                    ["percent complete", "percent remaining"],
                    progress,
                    100,
                    kit,
                ))
                .children(
                    (!state.venture.bundled || core || app.busy == Some(Operation::Update)).then(
                        || {
                            rune::row()
                                .gap(6.0)
                                .child(operation(product, Operation::Pause, "Pause", kit))
                                .child(operation(product, Operation::Cancel, "Cancel", kit))
                        },
                    ),
                );
        } else if let Some(op) = app.failed {
            if op != Operation::Uninstall {
                row = row.child(operation(product, op, "Retry", kit).self_start());
            }
        } else if let Some(version) = &app.status.staged {
            row = row
                .child(views::line(
                    format!("{version} downloaded and verified. Installation is unavailable in this build."),
                    kit,
                ))
                .child(operation(product, Operation::Cancel, "Discard download", kit).self_start());
        } else if app.status.update_available() {
            let label = if state.venture.bundled || core {
                "Download update"
            } else {
                "Update"
            };
            row = row.child(operation(product, Operation::Update, label, kit).self_start());
        }
        list = list.child(row);
    }
    if state.venture.bundled {
        list = list
            .child(views::heading("Embedded companion", kit))
            .child(views::quiet(
                "Included in the matching Venture + Workstation package.",
                kit,
            ))
            .child(views::heading("Assistant worker and model", kit))
            .child(views::quiet(
                "Included in the matching Venture + Workstation package.",
                kit,
            ));
    }
    material::glass_panel(
        list.child(button::<State>(
            "venture-check",
            "Check for updates",
            kit,
            |state, _| state.refresh_venture_catalog(),
        ))
        .children((!state.venture.bundled).then(|| super::packs::panel(state, kit))),
        prefs,
    )
}

fn inbox(state: &State, kit: &Kit) -> El {
    let notices = &state.venture.preferences.notices;
    let unread = notices.iter().filter(|notice| !notice.read).count();
    let mut body = rune::col()
        .gap(10.0)
        .child(views::heading("Inbox", kit))
        .child(views::quiet(
            if unread == 0 {
                "No unread application notices".into()
            } else {
                format!("{unread} unread application notices")
            },
            kit,
        ))
        .children(
            notices
                .iter()
                .filter(|n| !n.read)
                .take(12)
                .map(|n| views::line(n.description(), kit)),
        );
    if unread > 0 {
        body = body.child(button::<State>(
            "venture-read",
            "Mark notices read",
            kit,
            |state, _| state.read_app_notices(),
        ));
    }
    if state.venture.preferences.notice_error {
        body = body.child(views::quiet(
            "Notice history unavailable. Local records have been preserved.",
            kit,
        ));
    }
    if state.inbox_available() {
        body = body.child(button::<State>(
            "venture-inbox-open",
            &format!("Workstation Inbox ({})", state.inbox.unread()),
            kit,
            |state, tx| {
                state.venture.open = false;
                state.open_workspace_route(WorkspaceRoute::Inbox, tx);
            },
        ));
    }
    if notices.len() > unread {
        body = body.child(views::heading("Recent activity", kit)).children(
            notices
                .iter()
                .filter(|notice| notice.read)
                .take(12)
                .map(|notice| views::line(notice.description(), kit)),
        );
    }
    body
}

fn assistant(state: &State, kit: &Kit) -> El {
    let mut body = rune::col().child(views::heading("Assistant", kit));
    if !state.inbox_available() {
        return body.child(views::quiet("Connect Workstation to use Assistant.", kit));
    }
    if state.guided_inbox() {
        body = body.children(state.guided_starter_questions().map(|(key, prompt)| {
            button::<State>(
                &format!("venture-starter-{key}"),
                prompt,
                kit,
                move |state, tx| {
                    state.return_to_workstation(tx);
                    state.open_workspace_route(WorkspaceRoute::Assistant, tx);
                    state.activate_starter_question(key, prompt, tx);
                },
            )
            .self_start()
        }));
    }
    body.child(
        button::<State>(
            "venture-assistant-open",
            "Open Workstation Assistant",
            kit,
            |state, tx| {
                state.return_to_workstation(tx);
                state.open_workspace_route(WorkspaceRoute::Assistant, tx);
            },
        )
        .self_start(),
    )
}

pub(crate) fn view(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    prefs: ViewPreferences,
    layers: &mut Vec<El>,
) -> El {
    let [width, height] = cx.layout_size("native-canvas").unwrap_or([640.0, 480.0]);
    let rail_width = shell::rail_width(width);
    let active_drawer = state.venture.drawer.filter(|_| {
        !state.settings_open && !state.venture.review_packs && state.venture.confirm.is_none()
    });
    let mut context_width = chrome::EDGE_WIDTH;
    let mut edge = None;
    if let Some(mode) = active_drawer {
        let body = match mode {
            Drawer::Inbox => inbox(state, kit),
            Drawer::Assistant => assistant(state, kit),
        };
        let context = chrome::context_panel(
            state,
            views::scroll(body, "venture-context-content"),
            mode,
            kit,
            prefs,
        );
        if width >= 960.0 {
            context_width = chrome::DOCK_WIDTH;
            edge = Some(context);
        } else {
            edge = Some(rune::el().w(chrome::EDGE_WIDTH).min_w(chrome::EDGE_WIDTH));
            layers.push(
                context
                    .pin(None, Some(8.0), Some(8.0), Some(8.0))
                    .role("dialog")
                    .modal_tx(true, chrome::close_context)
                    .modal_click_outside(true),
            );
        }
    }
    let main_width = (width - rail_width - context_width - 40.0).max(240.0);
    let main = match state.venture.tab {
        Tab::Home => home::applications(state, kit, main_width, height),
        Tab::Apps => match state.venture.hub {
            Some(product) => rune::col().child(hub(state, product, kit, prefs)),
            None => home::library(state, kit, main_width),
        },
        Tab::Downloads => downloads(state, kit, prefs),
    };
    let destination = match (state.venture.tab, state.venture.hub) {
        (Tab::Apps, Some(Product::Bbk)) => Destination::Bbk,
        (Tab::Apps, Some(Product::Vigil)) => Destination::Vigil,
        _ => Destination::Home,
    };
    let inset = cx.titlebar_inset();
    rune::row()
        .w_full()
        .h_full()
        .fill(theme::hex("#0B1117").alpha(if prefs.matte() { 1.0 } else { 0.78 }))
        .child(shell::product_rail::<State>(
            destination,
            rail_width,
            kit,
            State::select_suite_destination,
        ))
        .child(
            rune::col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(chrome::header(
                    state,
                    kit,
                    (inset - rail_width).max(0.0),
                    height,
                ))
                .child(rune::el().w_full().h(1.0).fill(theme::divider()))
                .child(chrome::tabs(state, kit).pt(8.0))
                .child(views::scroll(main, "venture-main")),
        )
        .child(edge.unwrap_or_else(|| chrome::context_rail(state, kit, prefs)))
}
