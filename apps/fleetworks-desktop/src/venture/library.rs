//! Applications, product details and package progress. One vertical scroll owner per pane.

mod chrome;
pub(super) mod home;

use fleetworks_launch::{Action, Product};
use fleetworks_ui::shell::{self, Destination};
use fleetworks_ui::{button, ViewPreferences};
use fleetworks_updater::Operation;
use rune::{Cx, El, Tx};
use rune_kit::Kit;

use super::{name, App, Drawer, Tab};
use crate::app::State;
use crate::workspace_navigation::WorkspaceRoute;
use crate::{material, theme, views};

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
    state.venture.release_notes_open = false;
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
    let label = match (product, primary_label(state.venture.app(product))) {
        (Product::Bbk, "Launch") => "Play Classic",
        (Product::Vigil, "Launch") => "Launch Vigil",
        (_, label) => label,
    };
    let accent = home::accent(product);
    home::action(
        &format!("primary-{}", name(product)),
        label,
        kit,
        move |state, tx| activate(state, product, tx),
    )
    .description(format!("{label} {}", name(product)))
    .center()
    .px(21.0)
    .gap(12.0)
    .min_w(155.0)
    .h(54.0)
    .radius(11.0)
    .fill(accent)
    .hover(theme::hex("#f4f9f9"))
    .press(accent.alpha(0.85))
    .child(
        rune::text(label)
            .font(kit.ty.body_medium)
            .color(theme::hex("#081317")),
    )
    .child(
        shell::glyph(
            if state.venture.app(product).installed && product == Product::Bbk {
                shell::Glyph::Play
            } else {
                shell::Glyph::ArrowUpRight
            },
            17.0,
            theme::hex("#081317"),
        )
        .a11y_hidden(),
    )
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

fn stage_only(state: &State, product: Product) -> bool {
    product == Product::Venture
        || (state.venture.bundled && !fleetworks_launch::nightly_activation_supported())
}

fn release_notes(state: &State, kit: &Kit) -> El {
    button::<State>(
        "venture-release-notes",
        "Release notes",
        kit,
        |state, tx| {
            state.venture.release_notes_open = !state.venture.release_notes_open;
            if state.venture.release_notes_open {
                tx.scroll_into_view("venture-release-notes-content");
            }
        },
    )
    .expanded(state.venture.release_notes_open)
}

fn hub(state: &State, product: Product, kit: &Kit, prefs: ViewPreferences, width: f32) -> El {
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
    let can_open_studio = !state.startup.active()
        && match product {
            Product::Bbk => state.studio_bbk_supported(),
            Product::Vigil => state.watch_supported(),
            Product::Venture => false,
        };
    let wide = width >= 680.0;
    let hero_height = if wide { 366.0 } else { 245.0 };
    let hero = rune::col()
        .key("venture-product-hero")
        .size(width, hero_height)
        .clip_rounded(12.0)
        .child(shell::hero(home::glyph(product), width, hero_height).absolute(0.0, 0.0))
        .child(
            rune::col()
                .h_full()
                .gap(if wide { 13.0 } else { 8.0 })
                .padding(if wide { 24.0 } else { 16.0 })
                .child(if status_text.len() <= 40 {
                    home::badge(&status_text, home::accent(product), kit)
                } else {
                    views::quiet(&status_text, kit).max_w(width * 0.8)
                })
                .child(
                    rune::text(title)
                        .role("heading")
                        .font(rune::TextStyle {
                            size: if wide { 56.0 } else { 38.0 },
                            line_height: if wide { 60.0 } else { 43.0 },
                            ..kit.ty.body_medium
                        })
                        .color(kit.c.text_base),
                )
                .child(
                    rune::text(summary(product, state.venture.bundled))
                        .font(rune::TextStyle {
                            size: if wide { 18.0 } else { 14.0 },
                            line_height: if wide { 26.0 } else { 19.0 },
                            ..kit.ty.body
                        })
                        .color(kit.c.text_base)
                        .wrap()
                        .max_w(if wide {
                            488.0
                        } else {
                            (width - 32.0).max(190.0)
                        }),
                )
                .child(rune::el().grow(1.0))
                .child(
                    rune::row()
                        .center_y()
                        .flex_wrap()
                        .gap(8.0)
                        .child(primary(state, product, kit))
                        .children((app.installed && can_open_studio).then(|| {
                            button::<State>(
                                "venture-studio",
                                "Open Studio",
                                kit,
                                move |state, tx| {
                                    state.return_to_workstation(tx);
                                    state.open_workspace_route(WorkspaceRoute::Studio, tx);
                                    match product {
                                        Product::Bbk => state.open_studio_bbk(tx),
                                        Product::Vigil => state.open_studio_vigil(tx),
                                        Product::Venture => {}
                                    }
                                },
                            )
                            .h(54.0)
                            .px(18.0)
                            .radius(11.0)
                            .fill(theme::hex("#222c3b"))
                        })),
                ),
        )
        .child(
            shell::icon_button::<State>(
                "venture-back",
                "All applications",
                shell::Glyph::Back,
                false,
                home::accent(product),
                kit,
                move |state, tx| {
                    state.venture.hub = None;
                    state.venture.confirm = None;
                    state.venture.release_notes_open = false;
                    tx.scroll_into_view(format!("details-{title}"));
                    tx.focus(format!("details-{title}"), true);
                },
            )
            .absolute(width - 53.0, 13.0)
            .fill(theme::hex("#172131"))
            .radius(9.0),
        );
    let platform = format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH);
    let storage = if packages.peak_bytes > 0 {
        format!("{:.1} MiB", packages.peak_bytes as f64 / 1048576.0)
    } else {
        "Unavailable".to_owned()
    };
    let metrics = [
        ("Installed version", current),
        ("Available version", available),
        ("Peak storage", storage.as_str()),
        ("Platform", platform.as_str()),
    ];
    let mut body = rune::col()
        .gap(19.0)
        .child(
            rune::row()
                .center_y()
                .gap(12.0)
                .child(
                    rune::text(if app.installed {
                        "Installed package"
                    } else {
                        "Package details"
                    })
                    .font(rune::TextStyle {
                        size: 22.0,
                        line_height: 27.0,
                        ..kit.ty.body_medium
                    })
                    .color(kit.c.text_base)
                    .role("heading"),
                )
                .child(rune::el().grow(1.0))
                .children(
                    state
                        .venture
                        .bundled
                        .then(|| home::badge("Bundled", home::accent(product), kit)),
                ),
        )
        .child(
            rune::row()
                .flex_wrap()
                .gap(18.0)
                .children(metrics.map(|(label, value)| {
                    rune::col()
                        .min_w(if wide { 134.0 } else { 110.0 })
                        .grow(1.0)
                        .gap(2.0)
                        .child(views::quiet(label, kit))
                        .child(
                            rune::text(value)
                                .font(rune::TextStyle {
                                    size: 19.0,
                                    line_height: 23.0,
                                    ..kit.ty.body_medium
                                })
                                .color(kit.c.text_base)
                                .wrap_anywhere(),
                        )
                })),
        )
        .child(rune::el().w_full().h(1.0).fill(theme::divider()))
        .child(views::quiet(permissions, kit));
    if packages.available.is_some() && !state.venture.bundled {
        body = body.child(views::quiet(
            format!(
                "Download {:.1} MiB",
                packages.download_bytes as f64 / 1048576.0
            ),
            kit,
        ));
    }
    if app.installed && product == Product::Vigil && !can_open_studio {
        body = body.child(views::quiet(
            "Connect a registered Embedded workstation to open Vigil Studio.",
            kit,
        ));
    }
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
                .flex_wrap()
                .gap(8.0)
                .children(
                    (packages.update_available()
                        && (packages.staged.is_none() || !stage_only(state, product)))
                    .then(|| {
                        operation(
                            product,
                            Operation::Update,
                            if stage_only(state, product) {
                                "Download update"
                            } else if packages.staged.is_some() {
                                "Install update"
                            } else {
                                "Update"
                            },
                            kit,
                        )
                    }),
                )
                .child(
                    operation(product, Operation::Repair, "Repair", kit)
                        .h(42.0)
                        .px(20.0)
                        .radius(9.0)
                        .fill(theme::hex("#202a3b")),
                )
                .children(
                    (!stage_only(state, product))
                        .then(|| operation(product, Operation::Rollback, "Roll back", kit)),
                )
                .child(
                    button::<State>("venture-remove", "Remove", kit, |state, tx| {
                        state.venture.review_packs = false;
                        state.venture.confirm = Some(Operation::Uninstall);
                        tx.focus("venture-keep", true);
                        tx.scroll_into_view("venture-removal");
                    })
                    .h(42.0)
                    .px(20.0)
                    .radius(9.0)
                    .fill(theme::hex("#231b26")),
                )
                .child(rune::el().grow(1.0))
                .children((!packages.notes.is_empty()).then(|| release_notes(state, kit))),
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
    let settings = button::<State>(
        "venture-product-settings",
        "Package settings",
        kit,
        move |state, _| state.open_product_settings(product),
    )
    .self_start();
    if !packages.notes.is_empty() && (!app.installed || app.busy.is_some()) {
        body = body.child(release_notes(state, kit).self_start());
    }
    if state.venture.release_notes_open && !packages.notes.is_empty() {
        body = body.child(
            views::line(packages.notes.clone(), kit)
                .wrap_anywhere()
                .key("venture-release-notes-content"),
        );
    }
    rune::col()
        .child(hero)
        .child(
            material::glass_panel(body.padding(23.0), prefs)
                .radius(14.0)
                .fill(theme::hex("#141b29")),
        )
        .child(settings)
}

fn downloads(state: &State, kit: &Kit, prefs: ViewPreferences) -> El {
    let mut list = rune::col()
        .gap(12.0)
        .child(views::task_heading("Downloads", kit))
        .child(views::line(
            "Manage local app packages and optional runtime packs.",
            kit,
        ));
    let mut core_panel = None;
    for product in [Product::Bbk, Product::Vigil, Product::Venture] {
        let app = state.venture.app(product);
        let core = product == Product::Venture;
        let progress_active = matches!(
            app.busy,
            Some(Operation::Install | Operation::Update | Operation::Resume | Operation::Repair)
        );
        let show_install = !core
            && !app.installed
            && app.busy.is_none()
            && app.failed.is_none()
            && app.status.available.is_some()
            && app.status.staged.is_none()
            && !app.paused;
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
        let version_summary = [
            installed.map(|version| format!("Installed {version}")),
            app.status
                .available
                .as_ref()
                .map(|version| format!("Available {version}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let mut row = rune::col()
            .key(format!("venture-download-package-{product:?}"))
            .gap(7.0)
            .padding(22.0)
            .child(
                rune::row()
                    .center_y()
                    .gap(9.0)
                    .child(shell::glyph(
                        home::glyph(product),
                        22.0,
                        home::accent(product),
                    ))
                    .child(
                        rune::col()
                            .gap(3.0)
                            .min_w(0.0)
                            .grow(1.0)
                            .child(
                                rune::text(title)
                                    .font(rune::TextStyle {
                                        size: 19.0,
                                        line_height: 24.0,
                                        ..kit.ty.body_medium
                                    })
                                    .color(kit.c.text_base)
                                    .wrap(),
                            )
                            .children(
                                show_install.then(|| views::quiet(version_summary.clone(), kit)),
                            ),
                    )
                    .children((app.status.staged.is_none() && !show_install).then(|| {
                        let status = status(app);
                        if app.failed.is_some() || status.len() > 40 {
                            views::quiet(status, kit).max_w(240.0)
                        } else {
                            home::badge(
                                &status,
                                if progress_active {
                                    home::accent(Product::Venture)
                                } else {
                                    home::accent(product)
                                },
                                kit,
                            )
                        }
                    }))
                    .children(show_install.then(|| {
                        let ink = theme::hex("#081317");
                        home::action(
                            &format!("{title}-Install"),
                            "Install",
                            kit,
                            move |state, _| {
                                state.app_operation(product, Operation::Install);
                            },
                        )
                        .h(44.0)
                        .min_w(124.0)
                        .center()
                        .gap(14.0)
                        .radius(10.0)
                        .fill(home::accent(product))
                        .hover(theme::hex("#d3f8f3"))
                        .child(rune::text("Install").font(kit.ty.body_medium).color(ink))
                        .child(shell::glyph(shell::Glyph::ArrowUpRight, 15.0, ink).a11y_hidden())
                    })),
            )
            .children(core.then(|| {
                views::quiet(
                    "Shared core package for the Venture shell and Workstation.",
                    kit,
                )
            }))
            .children(
                (!show_install && !progress_active && !version_summary.is_empty())
                    .then(|| views::quiet(version_summary, kit)),
            );
        if let Some(version) = app
            .status
            .bundled_version
            .as_ref()
            .filter(|_| !progress_active && !show_install)
        {
            row = row.child(views::quiet(
                format!("Included with this installer · {version}"),
                kit,
            ));
        }
        let refreshed = i64::try_from(app.status.refreshed_at)
            .ok()
            .filter(|epoch| *epoch > 0)
            .and_then(|epoch| chrono::DateTime::from_timestamp(epoch, 0));
        if let Some(time) = refreshed.filter(|_| core || app.failed.is_some()) {
            row = row.child(views::quiet(
                format!("Checked {}", time.format("%d %b, %H:%M UTC")),
                kit,
            ));
        }
        if let Some(preview) = app
            .status
            .preview_installer
            .as_ref()
            .filter(|_| app.busy.is_none() && !app.paused)
        {
            let version = preview
                .version
                .split_once(".g")
                .map_or(preview.version.as_str(), |(build, _)| build);
            row = row
                .child(views::quiet(format!("Manual install · {version}"), kit))
                .child(
                    button::<State>(
                        "venture-preview-installer",
                        "Download preview installer",
                        kit,
                        |state, tx| {
                            if state.fixture {
                                return;
                            }
                            let app = state.venture.app_mut(Product::Venture);
                            if let Some(preview) = &app.status.preview_installer {
                                app.remedy = tx
                                    .open_url(&preview.download_url)
                                    .err()
                                    .map(|_| "Could not open the preview download.");
                            }
                        },
                    )
                    .self_start(),
                );
        }
        if app.paused {
            row = row.child(
                rune::row()
                    .gap(6.0)
                    .child(operation(product, Operation::Resume, "Resume", kit))
                    .child(operation(product, Operation::Cancel, "Cancel", kit)),
            );
        } else if progress_active {
            let progress = (app.status.fraction.clamp(0.0, 1.0) * 100.0) as u64;
            let total = app.status.download_bytes as f64 / 1048576.0;
            row = row
                .child(views::line(
                    match app.busy {
                        Some(Operation::Repair) => "Repairing package",
                        Some(Operation::Update) => "Downloading update",
                        _ => "Downloading package",
                    },
                    kit,
                ))
                .child(
                    fleetworks_ui::chart::proportional_bar::<State>(
                        &format!("{}-progress", name(product)),
                        "Download",
                        &[
                            fleetworks_ui::chart::Segment {
                                key: "included",
                                label: "percent complete",
                                count: progress,
                                color: home::accent(Product::Venture),
                                activate: None,
                            },
                            fleetworks_ui::chart::Segment {
                                key: "other",
                                label: "percent remaining",
                                count: 100 - progress,
                                color: theme::hex("#354256"),
                                activate: None,
                            },
                        ],
                        kit,
                    )
                    .clip_rounded(5.0),
                )
                .child(
                    rune::row()
                        .center_y()
                        .gap(8.0)
                        .children((total > 0.0).then(|| {
                            views::quiet(
                                format!(
                                    "{:.1} MiB of {total:.1} MiB",
                                    total * progress as f64 / 100.0
                                ),
                                kit,
                            )
                        }))
                        .child(rune::el().grow(1.0))
                        .child(views::line(format!("{progress}%"), kit)),
                )
                .children(
                    (!state.venture.bundled
                        || core
                        || !stage_only(state, product)
                        || app.busy == Some(Operation::Update))
                    .then(|| {
                        rune::row()
                            .gap(6.0)
                            .child(operation(product, Operation::Pause, "Pause", kit))
                            .child(operation(product, Operation::Cancel, "Cancel", kit))
                    }),
                );
        } else if let Some(op) = app.failed {
            if op != Operation::Uninstall {
                row = row.child(operation(product, op, "Retry", kit).self_start());
            }
        } else if let Some(version) = &app.status.staged {
            let only_download = stage_only(state, product);
            let message = if only_download {
                format!(
                    "{version} downloaded and verified. Installation is unavailable in this build."
                )
            } else {
                format!(
                    "{version} downloaded and verified. Close the application before installing."
                )
            };
            row = row.child(views::line(message, kit)).child(
                rune::row()
                    .gap(6.0)
                    .flex_wrap()
                    .children(
                        (!only_download)
                            .then(|| operation(product, Operation::Update, "Install update", kit)),
                    )
                    .child(operation(
                        product,
                        Operation::Cancel,
                        "Discard download",
                        kit,
                    )),
            );
        } else if app.status.update_available() {
            let label = if stage_only(state, product) {
                "Download update"
            } else {
                "Update"
            };
            row = row.child(operation(product, Operation::Update, label, kit).self_start());
        }
        let panel = material::glass_panel(row, prefs)
            .radius(13.0)
            .fill(theme::hex("#141c2b"));
        if core {
            core_panel = Some(panel);
        } else {
            list = list.child(panel);
        }
    }
    if state.venture.bundled {
        list = list.child(material::glass_panel(
            rune::col()
                .gap(6.0)
                .padding(14.0)
                .child(views::heading("Embedded companion", kit))
                .child(views::heading("Assistant worker and model", kit))
                .child(views::quiet(
                    "Included in the matching Venture + Workstation package.",
                    kit,
                )),
            prefs,
        ));
    } else {
        list = list.child(
            material::glass_panel(super::packs::panel(state, kit).padding(24.0), prefs)
                .radius(13.0)
                .fill(theme::hex("#141c2b")),
        );
    }
    list.children(core_panel).child(
        button::<State>("venture-check", "Check for updates", kit, |state, _| {
            state.refresh_venture_catalog()
        })
        .self_end()
        .h(43.0)
        .px(19.0)
        .radius(10.0)
        .fill(theme::hex("#222b3b")),
    )
}

fn context_mode(state: &State) -> Option<Drawer> {
    state.venture.drawer.filter(|_| {
        state.venture.open
            && !state.settings_open
            && !state.venture.review_packs
            && state.venture.confirm.is_none()
    })
}

pub(super) fn dismiss_context(state: &mut State, tx: &mut Tx) {
    if !state.venture_assistant_visible() || !state.dismiss_inbox_detail(tx) {
        chrome::close_context(state, tx);
    }
}

impl State {
    pub(crate) fn venture_notices_visible(&self) -> bool {
        context_mode(self) == Some(Drawer::Inbox) && self.inbox_available()
    }

    pub(crate) fn venture_assistant_visible(&self) -> bool {
        context_mode(self) == Some(Drawer::Assistant) && self.inbox_available()
    }

    pub(crate) fn enter_workstation_notice(&mut self, tx: &mut Tx) {
        if self.venture_notices_visible() {
            self.return_to_workstation(tx);
            self.inbox.open = true;
            self.select_inbox_tab(crate::inbox::DrawerTab::Notifications, tx);
        }
    }

    fn mark_shared_notices_read(&mut self, _: &mut Tx) {
        if context_mode(self) != Some(Drawer::Inbox) {
            return;
        }
        if self.venture_notices_visible() {
            self.mark_workstation_notices_read();
        }
        if self
            .venture
            .preferences
            .notices
            .iter()
            .any(|notice| !notice.read)
        {
            self.read_app_notices();
        }
    }
}

fn inbox(state: &State, kit: &Kit, prefs: ViewPreferences) -> El {
    let notices = &state.venture.preferences.notices;
    let connected = state.venture_notices_visible();
    let unread = chrome::unread_notices(state);
    let query = state.inbox.search_query().to_lowercase();
    let notices = notices
        .iter()
        .map(|notice| (notice, notice.description()))
        .filter(|(_, description)| query.is_empty() || description.to_lowercase().contains(&query));
    let mut body = rune::col()
        .gap(10.0)
        .child(material::glass_control(
            crate::inbox::notification_search(state)
                .build(kit)
                .key("inbox-filter")
                .w_full(),
            prefs,
        ))
        .child(
            rune::row()
                .center_y()
                .gap(8.0)
                .child(
                    views::line("Notifications", kit)
                        .role("heading")
                        .grow(1.0)
                        .min_w(0.0),
                )
                .children((unread > 0).then(|| {
                    button::<State>(
                        "venture-read",
                        "Mark read",
                        kit,
                        State::mark_shared_notices_read,
                    )
                    .label("Mark all Inbox notices read")
                })),
        )
        .children(connected.then(|| crate::inbox::notification_rows(state, kit, prefs)))
        .children(
            (!connected)
                .then(|| views::quiet("Connect Workstation to see its notifications.", kit)),
        )
        .child(views::heading("Application updates", kit).role("heading"))
        .children(notices.take(12).map(|(notice, description)| {
            material::glass_panel(
                rune::row()
                    .center_y()
                    .gap(8.0)
                    .padding(8.0)
                    .children((!notice.read).then(|| {
                        rune::el()
                            .size(6.0, 6.0)
                            .radius(3.0)
                            .fill(Destination::Home.accent())
                            .a11y_hidden()
                    }))
                    .child(views::line(description, kit).grow(1.0).min_w(0.0)),
                prefs,
            )
        }));
    if state.venture.preferences.notices.is_empty() {
        body = body.child(views::quiet("Application update notices appear here.", kit));
    }
    if state.venture.preferences.notice_error {
        body = body.child(views::quiet(
            "Notice history unavailable. Local records have been preserved.",
            kit,
        ));
    }
    if !state.venture.preferences.notices.is_empty() {
        body = body.child(
            button::<State>(
                "venture-inbox-downloads",
                "View downloads",
                kit,
                |state, tx| {
                    state.select_venture_tab(Tab::Downloads, tx);
                },
            )
            .self_start(),
        );
    }
    body
}

fn assistant(state: &State, cx: &Cx<State>, kit: &Kit, prefs: ViewPreferences) -> El {
    if state.venture_assistant_visible() {
        return crate::inbox_qa::assistant_tab_panel(state, cx, kit, prefs, false);
    }
    views::scroll(
        rune::col().child(views::quiet("Connect Workstation to use Assistant.", kit)),
        "venture-context-content",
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
    let active_drawer = context_mode(state);
    let edge_width = chrome::edge_width(width);
    let mut context_width = edge_width;
    let mut edge = None;
    if let Some(mode) = active_drawer {
        let body = match mode {
            Drawer::Inbox => views::scroll(inbox(state, kit, prefs), "venture-context-content"),
            Drawer::Assistant => assistant(state, cx, kit, prefs),
        };
        let dock_width = chrome::dock_width(width);
        let context = chrome::context_panel(state, body, mode, dock_width, kit, prefs);
        if width >= 960.0 {
            context_width = dock_width;
            edge = Some(context);
        } else {
            edge = Some(rune::el().w(edge_width).min_w(edge_width));
            layers.push(
                context
                    .pin(None, Some(8.0), Some(8.0), Some(8.0))
                    .role("dialog")
                    .modal_tx(true, dismiss_context)
                    .modal_click_outside(true),
            );
        }
    }
    let main_width = (width - rail_width - context_width - 40.0).clamp(240.0, 1046.0);
    let tabs_top = if width >= 1280.0 && active_drawer.is_none() {
        28.0
    } else {
        8.0
    };
    let main = match state.venture.tab {
        Tab::Home => home::applications(state, kit, main_width, height),
        Tab::Apps => match state.venture.hub {
            Some(product) => hub(state, product, kit, prefs, main_width),
            None => home::library(state, kit, main_width, height),
        },
        Tab::Downloads => downloads(state, kit, prefs),
    };
    let destination = match (state.venture.tab, state.venture.hub) {
        (Tab::Apps, Some(Product::Bbk)) => Destination::Bbk,
        (Tab::Apps, Some(Product::Vigil)) => Destination::Vigil,
        _ => Destination::Home,
    };
    let inset = cx.titlebar_inset();
    let background = match destination {
        Destination::Bbk => shell::Glyph::Bbk,
        Destination::Vigil => shell::Glyph::Vigil,
        _ => shell::Glyph::Venture,
    };
    rune::row()
        .w_full()
        .h_full()
        .fill(theme::hex("#080e1e").alpha(if prefs.matte() { 1.0 } else { 0.93 }))
        .children((!prefs.matte() && width >= 960.0).then(|| {
            shell::artwork(background, width - rail_width, height)
                .absolute(rail_width, 0.0)
                .opacity(if destination == Destination::Home {
                    0.29
                } else {
                    0.12
                })
        }))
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
                    destination,
                ))
                .child(
                    rune::row()
                        .grow(1.0)
                        .min_h(0.0)
                        .child(
                            rune::col()
                                .w(0.0)
                                .grow(1.0)
                                .min_w(0.0)
                                .min_h(0.0)
                                .items_center()
                                .child(chrome::tabs(state, kit).w(main_width + 40.0).pt(tabs_top))
                                .child(views::scroll(main, "venture-main").w(main_width + 40.0)),
                        )
                        .child(edge.unwrap_or_else(|| {
                            chrome::context_rail(state, edge_width, kit, prefs)
                        })),
                ),
        )
}
