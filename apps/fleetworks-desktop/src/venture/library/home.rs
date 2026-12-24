//! The featured action and application tiles use the same package and launch paths.

use fleetworks_launch::Product;
use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_updater::Operation;
use rune::{Color, El, Key, Mods, TextStyle, Tx};
use rune_kit::Kit;

use super::{activate, open_hub, primary_label, status};
use crate::app::State;
use crate::theme;
use crate::venture::{name, App, Tab};
use crate::views;
use crate::workspace_navigation::WorkspaceRoute;

pub(super) fn featured(state: &State) -> Product {
    let app = &state.venture;
    app.hub.or(app.featured).unwrap_or_else(|| {
        let bbk = app.app(Product::Bbk);
        let vigil = app.app(Product::Vigil);
        if bbk.ready {
            Product::Bbk
        } else if vigil.ready {
            Product::Vigil
        } else {
            Product::Venture
        }
    })
}

pub(super) fn accent(product: Product) -> Color {
    match product {
        Product::Venture => theme::hex("#8abaff"),
        Product::Bbk => shell::gold(),
        Product::Vigil => shell::mint(),
    }
}

pub(super) fn glyph(product: Product) -> Glyph {
    match product {
        Product::Bbk => Glyph::Bbk,
        Product::Vigil => Glyph::Vigil,
        Product::Venture => Glyph::Workstation,
    }
}

pub(in crate::venture) fn action(
    key: &str,
    label: &str,
    kit: &Kit,
    handler: impl Fn(&mut State, &mut Tx) + Copy + 'static,
) -> El {
    rune::row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .on_press_tx(handler)
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != Mods::default()
                || !(event.key == Key::Enter || matches!(&event.key, Key::Text(s) if s == " "))
            {
                return false;
            }
            if !tx.key_repeat() {
                handler(state, tx);
            }
            true
        })
}

fn show_details(app: &App) -> bool {
    app.paused
        || app.opening
        || app
            .busy
            .is_some_and(|op| !app.installed || op != Operation::Refresh)
}

fn label(app: &App) -> &'static str {
    if show_details(app) {
        "Details"
    } else if !app.installed && app.status.available.is_none() && app.failed.is_none() {
        "Check"
    } else {
        primary_label(app)
    }
}

pub(super) fn launch_label(product: Product, app: &App) -> &'static str {
    match (product, label(app)) {
        (Product::Bbk, "Launch") => "Play Classic",
        (Product::Vigil, "Launch") => "Launch",
        (_, label) => label,
    }
}

pub(super) fn badge(label: &str, color: Color, kit: &Kit) -> El {
    rune::row()
        .self_start()
        .center_y()
        .px(10.0)
        .h(23.0)
        .gap(6.0)
        .radius(7.0)
        .fill(color.alpha(0.14))
        .child(
            rune::el()
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(color)
                .a11y_hidden(),
        )
        .child(rune::text(label).font(kit.ty.ui_medium).color(color))
}

fn select(state: &mut State, product: Product, tx: &mut Tx) {
    if product == Product::Venture {
        state.select_suite_destination(Destination::Workstation, tx);
        return;
    }
    let app = state.venture.app(product);
    if show_details(app) {
        open_hub(state, product, tx);
    } else {
        activate(state, product, tx);
    }
}

fn hero(state: &State, kit: &Kit, width: f32, height: f32) -> El {
    let product = featured(state);
    let app = state.venture.app(product);
    let accent = accent(product);
    let compact = height < 320.0 || width < 570.0;
    let title_size = if compact { 30.0 } else { 56.0 };
    let color = theme::hex("#F4F9F9");
    let title = name(product);
    let (cta, detail, icon) = if product == Product::Venture {
        (
            if state.startup.active() {
                "Set up Workstation"
            } else {
                "Open Workstation"
            }
            .to_owned(),
            "Your apps, saved sessions and workstation in one place.".to_owned(),
            Glyph::ArrowUpRight,
        )
    } else if show_details(app) {
        (format!("{title} details"), status(app), Glyph::ArrowUpRight)
    } else {
        (
            format!("{} {title}", label(app)),
            format!("{title} · {}", status(app)),
            if app.installed {
                Glyph::Play
            } else {
                Glyph::Downloads
            },
        )
    };
    let ink = theme::hex("#081317");
    let pad = if compact { 16.0 } else { 26.0 };
    rune::col()
        .key("venture-hero")
        .size(width, height)
        .clip_rounded(12.0)
        .fill(theme::hex("#141e27").alpha(home_opacity(state)))
        .border(1.0, theme::divider())
        .child(
            rune::col()
                .h_full()
                .w_full()
                .items_start()
                .justify_center()
                .padding(pad)
                .gap(if compact { 5.0 } else { 13.0 })
                .children((!compact).then(|| {
                    rune::text("CONTINUE WHERE YOU LEFT OFF")
                        .font(kit.ty.ui_medium)
                        .color(theme::hex("#e9bf99"))
                }))
                .child(
                    rune::text(if compact {
                        "Ready for what’s next."
                    } else {
                        "Ready for\nwhat’s next."
                    })
                    .role("heading")
                    .max_w((width * 0.64).max(220.0))
                    .wrap()
                    .font(TextStyle {
                        size: title_size,
                        line_height: title_size * 1.14,
                        ..kit.ty.body_medium
                    })
                    .color(color),
                )
                .child(
                    rune::text(detail)
                        .font(TextStyle {
                            size: if compact { 13.0 } else { 19.0 },
                            line_height: if compact { 17.0 } else { 27.0 },
                            ..kit.ty.body
                        })
                        .max_w(if compact {
                            (width - 2.0 * pad).max(120.0)
                        } else {
                            330.0
                        })
                        .wrap()
                        .color(color),
                )
                .child(rune::el().h(if compact { 2.0 } else { 6.0 }))
                .child(
                    rune::row()
                        .center_y()
                        .flex_wrap()
                        .gap(10.0)
                        .child(
                            action("venture-featured", &cta, kit, move |state, tx| {
                                select(state, product, tx)
                            })
                            .fill(accent)
                            .hover(theme::hex("#F4F9F9"))
                            .press(accent.alpha(0.85))
                            .h(if compact { 40.0 } else { 56.0 })
                            .min_w(144.0)
                            .px(22.0)
                            .center()
                            .gap(10.0)
                            .radius(10.0)
                            .child(
                                rune::text(cta)
                                    .font(kit.ty.body_medium)
                                    .color(ink)
                                    .a11y_hidden(),
                            )
                            .child(shell::glyph(icon, 18.0, ink).a11y_hidden()),
                        )
                        .children((!compact).then(|| {
                            action("venture-hero-apps", "My apps", kit, |state, tx| {
                                state.select_venture_tab(Tab::Apps, tx);
                                tx.focus("venture-apps", tx.by_keys() || tx.focus_visible());
                            })
                            .h(56.0)
                            .px(19.0)
                            .gap(12.0)
                            .center()
                            .radius(10.0)
                            .fill(theme::hex("#202936"))
                            .hover(theme::hex("#313c4c"))
                            .child(rune::text("My apps").font(kit.ty.body_medium).color(color))
                            .child(shell::glyph(Glyph::ArrowUpRight, 15.0, color).a11y_hidden())
                        })),
                ),
        )
}

fn home_opacity(state: &State) -> f32 {
    if state.accessibility.for_view(state.fixture, false).matte() {
        1.0
    } else {
        0.54
    }
}

fn tile(state: &State, kit: &Kit, product: Product, compact: bool, width: f32) -> El {
    let workstation = product == Product::Venture;
    let title = if workstation {
        "Workstation"
    } else {
        name(product)
    };
    let (key, hint, description) = if workstation {
        let hint = if state.startup.active() {
            "Set up"
        } else {
            "Open Studio"
        };
        (
            "venture-workstation-tile".to_owned(),
            hint,
            format!("{title} · {hint}"),
        )
    } else {
        let app = state.venture.app(product);
        (format!("primary-{title}"), label(app), status(app))
    };
    let title_text = rune::text(title)
        .font(if compact {
            kit.ty.ui_medium
        } else {
            kit.ty.body_medium
        })
        .color(theme::hex("#F4F9F9"));
    let help = if workstation || hint == "Details" {
        format!("{title} · {hint}")
    } else {
        format!("{hint} {title}")
    };
    let primary = action(&key, &help, kit, move |state, tx| {
        if workstation {
            if state.startup.active() {
                state.select_suite_destination(Destination::Workstation, tx);
            } else {
                state.return_to_workstation(tx);
                state.open_workspace_route(WorkspaceRoute::Studio, tx);
            }
        } else {
            select(state, product, tx);
        }
    })
    .description(description)
    .min_w(0.0)
    .w(0.0)
    .grow(1.0)
    .center_y()
    .gap(if compact { 6.0 } else { 12.0 })
    .h(if compact { 62.0 } else { 126.0 })
    .pl(if compact { 8.0 } else { 16.0 })
    .radius(12.0)
    .hover(kit.c.pressed)
    .press(theme::hex(theme::BORDER_SUBTLE))
    .child(shell::avatar(glyph(product), if compact { 32.0 } else { 36.0 }).a11y_hidden())
    .child(
        rune::col()
            .min_w(0.0)
            .grow(1.0)
            .gap(2.0)
            .child(title_text)
            .child(views::quiet(hint, kit).color(theme::hex("#A5B5BF"))),
    )
    .children(
        (workstation && !compact)
            .then(|| shell::glyph(Glyph::ArrowUpRight, 18.0, kit.c.text_base).a11y_hidden()),
    );
    rune::row()
        .min_w(0.0)
        .w(0.0)
        .grow(1.0)
        .center_y()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(theme::hex("#141E27").alpha(if workstation {
            home_opacity(state)
        } else {
            1.0
        }))
        .children(workstation.then(|| {
            rune::el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(12.0)
                .border(1.0, theme::divider())
                .inert()
                .a11y_hidden()
        }))
        .pr(if compact { 2.0 } else { 12.0 })
        .children(
            (!workstation && !compact)
                .then(|| shell::hero(glyph(product), width, 126.0).absolute(0.0, 0.0)),
        )
        .child(primary)
        .children((!workstation).then(|| {
            shell::icon_button::<State>(
                &format!("details-{title}"),
                &format!("{title} details"),
                Glyph::ArrowUpRight,
                false,
                accent(product),
                kit,
                move |state, tx| open_hub(state, product, tx),
            )
        }))
}

pub(super) fn applications(state: &State, kit: &Kit, width: f32, height: f32) -> El {
    let compact = width < 770.0;
    let hero_height = (height - 370.0).clamp(208.0, 492.0);
    let gap = if compact { 8.0 } else { 14.0 };
    let tile_width = (width - gap * 2.0) / 3.0;
    let tiles = rune::row().w_full().gap(gap).children(
        [Product::Venture, Product::Bbk, Product::Vigil]
            .map(|product| tile(state, kit, product, compact, tile_width)),
    );
    let heading = rune::text("My applications")
        .role("heading")
        .font(TextStyle {
            size: 21.0,
            line_height: 26.0,
            ..kit.ty.body_medium
        })
        .color(theme::hex("#F4F9F9"))
        .pt(if compact { 0.0 } else { 8.0 });
    let preview = "Nightly preview · Install these bundled apps offline. Vigil needs a registered Embedded workstation for live activity. Embedded and Assistant are included.";
    rune::col()
        .child(hero(state, kit, width, hero_height))
        .child(
            rune::row()
                .center_y()
                .child(heading)
                .child(rune::el().grow(1.0))
                .child(fleetworks_ui::button::<State>(
                    "venture-manage-apps",
                    "Manage apps",
                    kit,
                    |state, tx| {
                        state.select_venture_tab(Tab::Apps, tx);
                        tx.focus("venture-apps", tx.by_keys() || tx.focus_visible());
                    },
                )),
        )
        .child(tiles)
        .children(state.venture.bundled.then(|| views::quiet(preview, kit)))
}

pub(super) fn library(state: &State, kit: &Kit, width: f32, height: f32) -> El {
    let columns = width >= 690.0;
    let cover_width = if columns { (width - 28.0) / 3.0 } else { width };
    let cover_height = if columns {
        (height - 280.0).clamp(385.0, 568.0)
    } else {
        235.0
    };
    let cards = [Product::Venture, Product::Bbk, Product::Vigil]
        .map(|product| library_cover(state, kit, product, cover_width, cover_height));
    let shelf = if columns { rune::row() } else { rune::col() };
    rune::col()
        .gap(12.0)
        .child(views::task_heading("My applications", kit))
        .child(views::quiet(
            "Open an application or review its installed package.",
            kit,
        ))
        .child(
            shelf
                .pt(if columns { 24.0 } else { 4.0 })
                .gap(14.0)
                .children(cards),
        )
}

fn library_cover(state: &State, kit: &Kit, product: Product, width: f32, height: f32) -> El {
    let app = state.venture.app(product);
    let caption = if app.launch_error || app.failed.is_some() {
        "Needs attention"
    } else if app.paused {
        "Paused"
    } else if app.busy.is_some() || app.opening {
        "In progress"
    } else if app.ready {
        "Running"
    } else if app.installed {
        "Installed"
    } else if app.status.available.is_some() {
        "Available"
    } else {
        "Catalog unavailable"
    };
    let (title, subtitle, label, detail) = match product {
        Product::Venture => (
            "Workstation",
            "Datasets and analysis",
            if state.startup.active() {
                "Set up"
            } else {
                "Open Studio"
            },
            "Included",
        ),
        Product::Bbk => (
            "BBK",
            "Bombs, Banners & Knights",
            launch_label(product, app),
            caption,
        ),
        Product::Vigil => (
            "Vigil",
            "Local security awareness",
            launch_label(product, app),
            caption,
        ),
    };
    let color = accent(product);
    let label_key = if product == Product::Venture {
        "venture-workstation-tile".to_owned()
    } else {
        format!("primary-{title}")
    };
    let heading = rune::row()
        .center_y()
        .child(shell::avatar(glyph(product), 36.0))
        .child(rune::el().grow(1.0))
        .children((product != Product::Venture).then(|| {
            shell::icon_button::<State>(
                &format!("details-{title}"),
                &format!("{title} details"),
                Glyph::ArrowUpRight,
                false,
                color,
                kit,
                move |state, tx| open_hub(state, product, tx),
            )
        }));
    rune::col()
        .size(width, height)
        .clip_rounded(12.0)
        .fill(theme::hex("#0e1722").alpha(if product == Product::Venture {
            home_opacity(state)
        } else {
            1.0
        }))
        .children(
            (product != Product::Venture)
                .then(|| shell::artwork(glyph(product), width, height).absolute(0.0, 0.0)),
        )
        .children((product != Product::Venture).then(|| {
            rune::el()
                .absolute(0.0, height * 0.46)
                .size(width, height * 0.54)
                .gradient(
                    theme::hex("#050a16").alpha(0.0),
                    theme::hex("#050a16").alpha(0.96),
                )
                .inert()
        }))
        .child(
            rune::col()
                .h_full()
                .padding(17.0)
                .gap(8.0)
                .child(heading)
                .child(rune::el().grow(1.0))
                .child(views::task_heading(title, kit))
                .child(views::line(subtitle, kit))
                .child(badge(detail, color, kit))
                .child(
                    action(&label_key, label, kit, move |state, tx| {
                        if product == Product::Venture && !state.startup.active() {
                            state.return_to_workstation(tx);
                            state.open_workspace_route(WorkspaceRoute::Studio, tx);
                        } else {
                            select(state, product, tx);
                        }
                    })
                    .description(title)
                    .w_full()
                    .h(50.0)
                    .center()
                    .px(14.0)
                    .radius(10.0)
                    .fill(color)
                    .hover(theme::hex("#f4f9f9"))
                    .press(color.alpha(0.85))
                    .child(rune::el().w(17.0).grow(1.0))
                    .child(
                        rune::text(label)
                            .font(kit.ty.body_medium)
                            .color(theme::hex("#081317")),
                    )
                    .child(
                        rune::row().w(17.0).grow(1.0).justify_end().child(
                            shell::glyph(
                                if product == Product::Bbk && app.installed {
                                    Glyph::Play
                                } else {
                                    Glyph::ArrowUpRight
                                },
                                17.0,
                                theme::hex("#081317"),
                            )
                            .a11y_hidden(),
                        ),
                    ),
                ),
        )
}
