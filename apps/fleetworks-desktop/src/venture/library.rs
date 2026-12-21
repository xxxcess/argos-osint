//! Applications, product details and package progress. One vertical scroll owner per pane.

use fleetworks_launch::{Action, Product};
use fleetworks_ui::{button, ViewPreferences};
use fleetworks_updater::Operation;
use rune::{Cx, El, Tx};
use rune_kit::{IconButton, Kit};

use super::{name, App, Drawer, PRODUCTS};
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

fn open_hub(state: &mut State, product: Product, tx: &mut Tx) {
    state.venture.review_packs = false;
    state.venture.hub = Some(product);
    state.venture.drawer = None;
    state.venture.confirm = None;
    tx.scroll_to("venture-main", 0.0, 0.0);
    tx.focus("venture-back", tx.by_keys() || tx.focus_visible());
}

fn primary(state: &State, product: Product, kit: &Kit) -> El {
    let app = state.venture.app(product);
    let label = if matches!(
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
    };
    button::<State>(
        &format!("primary-{}", name(product)),
        label,
        kit,
        move |state, tx| {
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
        },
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

/// Use the two original illustrations from the approved Noziro Venture preview
/// (xxxcess/noziro 1c78865, site/assets/venture.webp). Only the artwork rectangles
/// render. Status, numbers, labels and controls always come from live state.
fn artwork(product: Product, width: f32) -> El {
    thread_local! {
        static PREVIEW: rune::Pixels = {
            let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
            let resource = cache.load(&include_bytes!("venture.webp")[..]);
            let _ = resource.wait();
            resource.pixels().clone()
        };
    }
    let x = if product == Product::Vigil {
        121.0
    } else {
        669.0
    };
    let scale = width / 516.0;
    let height = (344.0 * scale).min(280.0);
    let y = (173.0 * scale) + (344.0 * scale - height) / 2.0;
    rune::el()
        .w(width)
        .h(height)
        .clip_rounded(9.0)
        .inert()
        .a11y_hidden()
        .child(PREVIEW.with(|art| {
            rune::el()
                .absolute(-x * scale, -y)
                .size(1586.0 * scale, 992.0 * scale)
                .pixels(art)
        }))
}

fn card(state: &State, product: Product, kit: &Kit, prefs: ViewPreferences, width: f32) -> El {
    let app = state.venture.app(product);
    let title = name(product);
    let art = artwork(product, width - 36.0);
    material::glass_panel(
        rune::col()
            .padding(18.0)
            .gap(12.0)
            .w(width)
            .min_w(0.0)
            .child(art)
            .child(views::task_heading(title, kit))
            .child(views::line(summary(product, state.venture.bundled), kit).grow(1.0))
            .child(views::quiet(status(app), kit))
            .child(
                rune::row()
                    .gap(8.0)
                    .child(primary(state, product, kit))
                    .child(
                        button::<State>(
                            &format!("details-{title}"),
                            "Details",
                            kit,
                            move |state, tx| open_hub(state, product, tx),
                        )
                        .description(format!("{title} details")),
                    ),
            ),
        prefs,
    )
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
        "This preview omits Embedded and Assistant. Collection stays off until you connect a compatible Embedded workstation and confirm Start Vigil."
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
                    packages
                        .available
                        .as_ref()
                        .filter(|version| version.as_str() != current)
                        .map(|_| operation(product, Operation::Update, "Update", kit)),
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
        .child(views::heading("Downloads", kit));
    for product in PRODUCTS {
        let app = state.venture.app(product);
        let mut row = rune::col()
            .gap(6.0)
            .child(views::heading(name(product), kit))
            .child(views::quiet(status(app), kit));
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
                .children((!state.venture.bundled).then(|| {
                    rune::row()
                        .gap(6.0)
                        .child(operation(product, Operation::Pause, "Pause", kit))
                        .child(operation(product, Operation::Cancel, "Cancel", kit))
                }));
        } else if let Some(op) = app.failed {
            if op != Operation::Uninstall {
                row = row.child(operation(product, op, "Retry", kit).self_start());
            }
        }
        list = list.child(row);
    }
    material::glass_panel(
        list.child(button::<State>(
            "venture-check",
            if state.venture.bundled {
                "Check bundled apps"
            } else {
                "Check for updates"
            },
            kit,
            |state, _| state.refresh_venture_catalog(),
        ))
        .children((!state.venture.bundled).then(|| super::packs::panel(state, kit))),
        prefs,
    )
}

fn inbox(state: &State, kit: &Kit, prefs: ViewPreferences) -> El {
    let notices = &state.venture.preferences.notices;
    let unread = notices.iter().filter(|notice| !notice.read).count();
    let mut body = rune::col()
        .gap(10.0)
        .padding(16.0)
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
                .take(3)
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
    material::glass_panel(body, prefs)
}

fn quick_rail(kit: &Kit, prefs: ViewPreferences) -> El {
    let mut rail = rune::col()
        .w(62.0)
        .items_center()
        .py(18.0)
        .gap(18.0)
        .child(crate::startup::rail_mark(28.0).a11y_hidden());
    for product in PRODUCTS {
        rail = rail.child(
            IconButton::new(emblem(product))
                .label(format!("Open {}", name(product)))
                .on_press_tx(move |state: &mut State, tx| {
                    if state.venture.app(product).installed {
                        state.launch_app(product, Action::Open, None);
                    } else {
                        open_hub(state, product, tx);
                    }
                })
                .build(kit)
                .key(format!("quick-{}", name(product)))
                .help(name(product)),
        );
    }
    material::glass(rail, material::GlassSurface::Chrome, prefs)
}

pub(crate) fn view(state: &State, cx: &Cx<State>, kit: &Kit, prefs: ViewPreferences) -> El {
    let width = cx.layout_size("native-canvas").map_or(640.0, |s| s[0]);
    let compact = width < 1040.0;
    let aside = (width * 0.25).clamp(270.0, 390.0);
    let card_width = if compact {
        width - 102.0
    } else {
        (width - 102.0 - aside - 16.0) * 0.5
    };
    let mut header = rune::row()
        .key("venture-header")
        .gap(10.0)
        .padding(12.0)
        .pl(cx.titlebar_inset() + 14.0)
        .center_y()
        .w_full()
        .children((!compact).then(|| views::heading("Fleetworks", kit)))
        .child(views::heading("Venture", kit).color(theme::hex(theme::ACCENT)))
        .child(
            button::<State>("venture-home", "Applications", kit, |state, tx| {
                state.venture.hub = None;
                state.venture.confirm = None;
                state.venture.drawer = None;
                state.venture.review_packs = false;
                tx.scroll_to("venture-main", 0.0, 0.0);
            })
            .border(1.0, theme::hex(theme::ACCENT)),
        )
        .child(button::<State>(
            "venture-workstation",
            "Workstation",
            kit,
            State::return_to_workstation,
        ))
        .child(rune::el().grow(1.0).window_drag());
    header = header.child(crate::app::host_pulse(state, kit, prefs, width >= 800.0));
    if !compact && state.connected() {
        for (label, reading) in ["CPU", "Memory", "Disk"]
            .into_iter()
            .zip(state.host_resource_readings())
        {
            header = header.child(views::quiet(
                format!("{label} {}", reading.percentage()),
                kit,
            ));
        }
    }
    header = header.child(
        IconButton::new(&icons::SETTINGS)
            .label("Settings")
            .on_press(State::open_workstation_settings)
            .build(kit)
            .key("open-workstation-settings"),
    );
    let mut main = rune::col();
    if compact {
        main = main.child(
            rune::row().gap(8.0).children(
                [
                    (Drawer::Inbox, "venture-inbox", "Inbox"),
                    (Drawer::Downloads, "venture-downloads", "Downloads"),
                ]
                .map(|(drawer, key, label)| {
                    button::<State>(key, label, kit, move |state, _| {
                        state.venture.review_packs = false;
                        state.venture.drawer =
                            (state.venture.drawer != Some(drawer)).then_some(drawer);
                    })
                    .expanded(state.venture.drawer == Some(drawer))
                }),
            ),
        );
        main = main.children(state.venture.drawer.map(|drawer| match drawer {
            Drawer::Inbox => inbox(state, kit, prefs),
            Drawer::Downloads => downloads(state, kit, prefs),
        }));
    }
    if let Some(product) = state.venture.hub {
        main = main.child(hub(state, product, kit, prefs));
    } else {
        let cards = if compact { rune::col() } else { rune::row() };
        main = main
            .child(views::task_heading("My applications", kit))
            .children(state.venture.bundled.then(|| views::quiet("Nightly preview • Install these bundled apps offline. Embedded and Assistant are not included.", kit)))
            .child(
                cards
                    .w_full()
                    .gap(16.0)
                    .children(PRODUCTS.map(|p| card(state, p, kit, prefs, card_width))),
            )
            .child(views::heading("Recent activity", kit));
        let notices = &state.venture.preferences.notices;
        if notices.is_empty() {
            main = main.child(views::quiet(
                "Installations and updates will appear here.",
                kit,
            ));
        } else {
            main = main.children(
                notices
                    .iter()
                    .take(12)
                    .map(|n| views::line(n.description(), kit)),
            );
        }
    }
    let mut body = rune::row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(quick_rail(kit, prefs))
        .child(views::scroll(main, "venture-main").w(0.0).min_w(0.0));
    if !compact {
        body = body.child(
            views::scroll_contents(
                rune::col()
                    .child(inbox(state, kit, prefs))
                    .child(downloads(state, kit, prefs)),
                "venture-activity",
            )
            .w(aside)
            .min_w(aside),
        );
    }
    rune::col()
        .w_full()
        .h_full()
        .child(material::glass(
            header,
            material::GlassSurface::Chrome,
            prefs,
        ))
        .child(body)
}
