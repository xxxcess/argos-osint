//! The featured action and application tiles use the same package and launch paths.

use fleetworks_launch::Product;
use fleetworks_ui::shell::{self, Glyph};
use fleetworks_updater::Operation;
use rune::{Color, El, Key, Mods, TextStyle, Tx};
use rune_kit::Kit;

use super::{activate, chrome, open_hub, primary_label, status};
use crate::app::State;
use crate::theme;
use crate::venture::{name, App, PRODUCTS};
use crate::views;

pub(super) fn featured(state: &State) -> Product {
    let app = &state.venture;
    app.hub.or(app.featured).unwrap_or_else(|| {
        let bbk = app.app(Product::Bbk);
        let vigil = app.app(Product::Vigil);
        if (bbk.ready && !vigil.ready) || (bbk.installed && !vigil.installed) {
            Product::Bbk
        } else {
            Product::Vigil
        }
    })
}

pub(super) fn accent(product: Product) -> Color {
    if product == Product::Bbk {
        shell::gold()
    } else {
        shell::mint()
    }
}

pub(super) fn glyph(product: Product) -> Glyph {
    match product {
        Product::Bbk => Glyph::Bbk,
        Product::Vigil => Glyph::Vigil,
        Product::Venture => Glyph::Operator,
    }
}

fn action(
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

fn select(state: &mut State, product: Product, tx: &mut Tx) {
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
    let compact = height < 260.0;
    let title_size = (width * 0.068).clamp(40.0, if compact { 46.0 } else { 68.0 });
    let color = theme::hex("#F4F9F9");
    let title = name(product);
    let kicker = if app.installed {
        "JUMP BACK IN"
    } else {
        "FEATURED APPLICATION"
    };
    let subtitle = match product {
        Product::Bbk => "Classic · Local play",
        _ => "Local activity",
    };
    let short_status = if app.opening {
        "Opening"
    } else if app.launch_error || app.failed.is_some() {
        "Needs attention"
    } else if app.paused {
        "Paused"
    } else if app.busy.is_some() {
        "In progress"
    } else if app.ready {
        "Running"
    } else if app.installed {
        "Installed"
    } else if app.status.available.is_none() {
        "Unavailable"
    } else if state.venture.bundled {
        "Included"
    } else {
        "Available"
    };
    let cta = if show_details(app) {
        format!("{title} details")
    } else {
        format!("{} {title}", label(app))
    };
    let icon = if show_details(app) {
        Glyph::ArrowUpRight
    } else if app.installed {
        Glyph::Play
    } else {
        Glyph::Downloads
    };
    let ink = theme::hex("#081317");
    let pad = if compact { 18.0 } else { 32.0 };
    rune::col()
        .key("venture-hero")
        .size(width, height)
        .clip_rounded(12.0)
        .child(shell::hero(glyph(product), width, height).absolute(0.0, 0.0))
        .child(
            rune::col()
                .h_full()
                .w_full()
                .items_start()
                .justify_end()
                .padding(pad)
                .gap(if compact { 5.0 } else { 10.0 })
                .child(
                    rune::text(kicker)
                        .font(TextStyle {
                            size: 11.0,
                            line_height: 14.0,
                            ..kit.ty.small_medium
                        })
                        .color(accent),
                )
                .child(
                    rune::text(title)
                        .role("heading")
                        .font(TextStyle {
                            size: title_size,
                            line_height: title_size * 1.1,
                            ..kit.ty.body_medium
                        })
                        .color(color),
                )
                .child(
                    rune::text(format!("{subtitle} · {short_status}"))
                        .font(kit.ty.body)
                        .color(color),
                )
                .child(rune::el().h(if compact { 2.0 } else { 6.0 }))
                .child(
                    action("venture-featured", &cta, kit, move |state, tx| {
                        select(state, product, tx)
                    })
                    .description(status(app))
                    .fill(accent)
                    .hover(theme::hex("#F4F9F9"))
                    .press(accent.alpha(0.85))
                    .h(46.0)
                    .min_w(144.0)
                    .px(22.0)
                    .center()
                    .gap(10.0)
                    .radius(6.0)
                    .child(shell::glyph(icon, 18.0, ink).a11y_hidden())
                    .child(
                        rune::text(cta)
                            .font(kit.ty.body_medium)
                            .color(ink)
                            .a11y_hidden(),
                    ),
                ),
        )
}

fn tile(state: &State, kit: &Kit, product: Product, compact: bool) -> El {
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
            chrome::studio(state, tx);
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
    .h(if compact { 62.0 } else { 78.0 })
    .pl(if compact { 8.0 } else { 16.0 })
    .radius(12.0)
    .hover(kit.c.pressed)
    .press(theme::hex(theme::BORDER_SUBTLE))
    .child(shell::avatar(glyph(product), if compact { 32.0 } else { 46.0 }).a11y_hidden())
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
        .fill(theme::hex("#141E27"))
        .pr(if compact { 2.0 } else { 12.0 })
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
    let hero_height = (height - 278.0).clamp(190.0, 300.0);
    let tiles = rune::row()
        .w_full()
        .gap(if compact { 8.0 } else { 14.0 })
        .children(PRODUCTS.map(|product| tile(state, kit, product, compact)))
        .child(tile(state, kit, Product::Venture, compact));
    let heading = rune::text("My applications")
        .role("heading")
        .font(TextStyle {
            size: 21.0,
            line_height: 26.0,
            ..kit.ty.body_medium
        })
        .color(theme::hex("#F4F9F9"))
        .pt(if compact { 0.0 } else { 8.0 });
    let preview = "Nightly preview · Install these bundled apps offline. Vigil needs a registered Embedded workstation for live activity. Embedded and Assistant are not included.";
    rune::col()
        .child(hero(state, kit, width, hero_height))
        .child(heading)
        .child(tiles)
        .children(state.venture.bundled.then(|| views::quiet(preview, kit)))
}
