//! Shared Fleet navigation, portraits and artwork. Product state stays in the caller.

use crate::{icons, theme::hex};
use rune::{Color, El, Icon, Key, Mods, Tx};
use rune_kit::Kit;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Glyph {
    Venture,
    Vigil,
    Bbk,
    Operator,
    Bot,
    Applications,
    Studio,
    HostPulse,
    Inbox,
    Settings,
    Downloads,
    Workstation,
    ArrowUpRight,
    Play,
    Stop,
    Back,
    Close,
    Files,
    Network,
    Tools,
    Plus,
}

/// A navigation destination in the native suite. Each app owns what selection does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Destination {
    Home,
    Workstation,
    Bbk,
    Vigil,
}

impl Destination {
    const ORDER: [Self; 4] = [Self::Home, Self::Workstation, Self::Bbk, Self::Vigil];

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Workstation => "Workstation",
            Self::Bbk => "BBK",
            Self::Vigil => "Vigil",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "suite-home",
            Self::Workstation => "suite-workstation",
            Self::Bbk => "suite-bbk",
            Self::Vigil => "suite-vigil",
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Home => Glyph::Applications,
            Self::Workstation => Glyph::Workstation,
            Self::Bbk => Glyph::Bbk,
            Self::Vigil => Glyph::Vigil,
        }
    }

    pub fn accent(self) -> Color {
        match self {
            Self::Home => hex("#c8b9fa"),
            Self::Workstation => hex("#bac4ff"),
            Self::Bbk => gold(),
            Self::Vigil => mint(),
        }
    }
}

/// Allow the work surface to retain more width on compact native windows.
pub fn rail_width(viewport_width: f32) -> f32 {
    if viewport_width < 800.0 {
        68.0
    } else {
        88.0
    }
}

/// Keep the destinations centered relative to the viewport, outside the caller's scrolling content.
pub fn product_rail<S: 'static>(
    active: Destination,
    width: f32,
    kit: &Kit,
    on_select: impl Fn(&mut S, Destination, &mut Tx) + 'static,
) -> El {
    let select = Rc::new(on_select);
    let links = rune::col()
        .gap(6.0)
        .items_center()
        .children(Destination::ORDER.map(|destination| {
            let selected = destination == active;
            let label = destination.label();
            let accent = destination.accent();
            let pointer = Rc::clone(&select);
            let keyboard = Rc::clone(&select);
            let item = rune::col()
                .key(destination.key())
                .role("button")
                .label(label)
                .help(label)
                .size(width - 8.0, 56.0)
                .center()
                .gap(4.0)
                .radius(12.0)
                .fill(if selected {
                    accent.alpha(0.13)
                } else {
                    Color::TRANSPARENT
                })
                .hover(Color::WHITE.alpha(0.09))
                .press(Color::WHITE.alpha(0.15))
                .focusable(true)
                .focus_ring(2.0, 2.0, kit.c.border_focus)
                .on_press_tx(move |state: &mut S, tx| pointer(state, destination, tx))
                .on_key(move |state: &mut S, event, tx| {
                    if event.mods != Mods::default()
                        || !(event.key == Key::Enter
                            || matches!(&event.key, Key::Text(s) if s == " "))
                    {
                        return false;
                    }
                    if !tx.key_repeat() {
                        keyboard(state, destination, tx);
                    }
                    true
                })
                .child(glyph(
                    destination.glyph(),
                    23.0,
                    if selected { accent } else { kit.c.icon_base },
                ))
                .child(
                    rune::text(label)
                        .font(rune::TextStyle {
                            size: 10.0,
                            line_height: 13.0,
                            ..kit.ty.small_medium
                        })
                        .color(if selected { accent } else { kit.c.text_muted })
                        .inert()
                        .a11y_hidden(),
                );
            if selected {
                item.description("Selected").child(
                    rune::el()
                        .absolute(0.0, 14.0)
                        .size(3.0, 28.0)
                        .radius(1.5)
                        .fill(accent)
                        .inert()
                        .a11y_hidden(),
                )
            } else {
                item
            }
        }));
    rune::col()
        .key("suite-product-rail")
        .role("navigation")
        .label("Fleetworks products")
        .w(width)
        .min_w(width)
        .h_full()
        .center()
        .fill(hex("#080c13"))
        .child(
            avatar(Glyph::Venture, 32.0)
                .key("brand-mark")
                .absolute((width - 32.0) / 2.0, 28.0),
        )
        .child(links)
}

pub fn mint() -> Color {
    hex("#63eddb")
}

pub fn gold() -> Color {
    hex("#ffca67")
}

thread_local! {
    static PREVIEW: rune::Pixels = {
        let cache = rune::ImageCache::new(Arc::new(|| {}));
        let image = cache.load(&include_bytes!("venture.webp")[..]);
        let _ = image.wait();
        image.pixels().clone()
    };
    static MARK: rune::Pixels = {
        let cache = rune::ImageCache::new(Arc::new(|| {}));
        let image = cache.svg(&include_bytes!("mark.svg")[..], 144.0, 2.0);
        let _ = image.wait();
        image.pixels().clone()
    };
    static HORIZON: rune::Pixels = load_artwork(include_bytes!("venture-horizon.webp"));
    static WORKSTATION_COVER: rune::Pixels = load_artwork(include_bytes!("workstation-cover.webp"));
}

fn load_artwork(bytes: &'static [u8]) -> rune::Pixels {
    let cache = rune::ImageCache::new(Arc::new(|| {}));
    let image = cache.load(bytes);
    let _ = image.wait();
    image.pixels().clone()
}

// Noziro Venture preview (xxxcess/noziro 1c78865, site/assets/venture.webp).
// Cover only the two 516 × 344 art rectangles, excluding every baked-in label.
fn crop(kind: Glyph, width: f32, height: f32, portrait: bool) -> (f32, f32, f32) {
    let left = if kind == Glyph::Vigil { 121.0 } else { 669.0 };
    let scale = (width / 516.0).max(height / 344.0) * if portrait { 1.15 } else { 1.0 };
    let focus_x = if kind == Glyph::Vigil { 0.66 } else { 0.47 };
    let focus_y = if portrait { 0.56 } else { 0.34 };
    (
        left * scale + (516.0 * scale - width) * focus_x,
        173.0 * scale + (344.0 * scale - height) * focus_y,
        scale,
    )
}

fn illustration(kind: Glyph, width: f32, height: f32, portrait: bool) -> El {
    let radius = if portrait { width * 0.5 } else { 12.0 };
    let frame = rune::el()
        .size(width, height)
        .clip_rounded(radius)
        .inert()
        .a11y_hidden();
    let cover = match kind {
        Glyph::Venture => Some(&HORIZON),
        Glyph::Workstation => Some(&WORKSTATION_COVER),
        _ => None,
    };
    if let Some(cover) = cover {
        return frame.child(cover.with(|pixels| {
            let (source_width, source_height) = pixels.size();
            let source_width = source_width.max(1) as f32;
            let source_height = source_height.max(1) as f32;
            let scale = (width / source_width).max(height / source_height);
            let (scaled_width, scaled_height) = (source_width * scale, source_height * scale);
            rune::el()
                .absolute((width - scaled_width) * 0.5, (height - scaled_height) * 0.5)
                .size(scaled_width, scaled_height)
                .pixels(pixels)
        }));
    }
    if !matches!(kind, Glyph::Vigil | Glyph::Bbk) {
        return frame.center().child(glyph(kind, width.min(height), mint()));
    }
    let (x, y, scale) = crop(kind, width, height, portrait);
    frame.child(PREVIEW.with(|art| {
        rune::el()
            .absolute(-x, -y)
            .size(1586.0 * scale, 992.0 * scale)
            .pixels(art)
    }))
}

/// Unshaded artwork for cards without overlaid text.
pub fn artwork(kind: Glyph, width: f32, height: f32) -> El {
    illustration(kind, width, height, false)
}

/// Background for a left-aligned title and actions. Place behind live controls.
pub fn hero(kind: Glyph, width: f32, height: f32) -> El {
    artwork(kind, width, height)
        .child(
            rune::el()
                .absolute(0.0, 0.0)
                .size(width, height)
                .linear_gradient(
                    std::f32::consts::FRAC_PI_2,
                    [
                        (0.0, hex("#050d14").alpha(0.95)),
                        (0.37, hex("#07121b").alpha(0.46)),
                        (0.78, hex("#07121b").alpha(0.0)),
                    ],
                ),
        )
        .child(
            rune::el()
                .absolute(0.0, height * 0.4)
                .size(width, height * 0.6)
                .gradient(hex("#061016").alpha(0.0), hex("#061016").alpha(0.74)),
        )
}

static OPERATOR: Icon = Icon {
    name: "fw-shell-operator",
    view: 40.0,
    body: r##"<defs><linearGradient id="sky" x2="0.3" y2="1"><stop stop-color="#86a4bf"/><stop offset="1" stop-color="#25374d"/></linearGradient><clipPath id="disc"><circle cx="20" cy="20" r="20"/></clipPath></defs>
    <g clip-path="url(#disc)"><circle cx="20" cy="20" r="20" fill="url(#sky)"/>
    <ellipse cx="20" cy="39" rx="14" ry="14" fill="#456383" stroke="#192637" stroke-width="2"/>
    <ellipse cx="20" cy="18" rx="12" ry="10" fill="#3e5a76"/>
    <ellipse cx="20" cy="18" rx="9.6" ry="7.1" fill="#4d7698" stroke="#cbd7e0" stroke-width="1.4"/>
    <ellipse cx="20" cy="18" rx="8" ry="5.8" fill="#0b192b"/>
    <circle cx="19" cy="15.4" r="1.45" fill="#e3f2ff"/></g>"##,
};

static PULSE: Icon = Icon {
    name: "fw-shell-pulse",
    view: 24.0,
    body: r#"<path d="M5 19V11M12 19V4M19 19V8" stroke="currentColor" stroke-width="3" stroke-linecap="round"/>"#,
};

static BELL: Icon = Icon {
    name: "fw-shell-bell",
    view: 24.0,
    body: r#"<path d="M6 9a6 6 0 1 1 12 0c0 5 2 6 2 8H4c0-2 2-3 2-8Zm4 11q2 2 4 0" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static SLIDERS: Icon = Icon {
    name: "fw-shell-sliders",
    view: 24.0,
    body: r#"<path d="M3 7h4m4 0h10M3 17h10m4 0h4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><g fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="9" cy="7" r="2.4"/><circle cx="15" cy="17" r="2.4"/></g>"#,
};

static DOWNLOAD: Icon = Icon {
    name: "fw-shell-download",
    view: 24.0,
    body: r#"<path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static ARROW: Icon = Icon {
    name: "fw-shell-arrow",
    view: 24.0,
    body: r#"<path d="M5 19 19 5M6 5h13v13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PLAY: Icon = Icon {
    name: "fw-shell-play",
    view: 24.0,
    body: r#"<path d="M6 4l14 8-14 8Z" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/>"#,
};

static STOP: Icon = Icon {
    name: "fw-shell-stop",
    view: 24.0,
    body: r#"<rect x="4" y="4" width="16" height="16" rx="2" fill="currentColor"/>"#,
};

static CLOSE: Icon = Icon {
    name: "fw-shell-close",
    view: 24.0,
    body: r#"<path d="M5 5l14 14M5 19 19 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

/// Circular rail or profile image. The brand mark keeps its original proportions.
pub fn avatar(kind: Glyph, size: f32) -> El {
    match kind {
        Glyph::Vigil | Glyph::Bbk => illustration(kind, size, size, true),
        Glyph::Venture => rune::row()
            .size(size, size)
            .center()
            .inert()
            .a11y_hidden()
            .child(MARK.with(|mark| rune::el().size(size * 144.0 / 176.0, size).pixels(mark))),
        Glyph::Operator => rune::icon(&OPERATOR, size).inert().a11y_hidden(),
        _ => rune::row()
            .size(size, size)
            .radius(size * 0.5)
            .fill(hex("#263849"))
            .center()
            .inert()
            .a11y_hidden()
            .child(glyph(kind, size * 0.58, mint())),
    }
}

/// Decorative only. Put the semantic name on the surrounding control.
pub fn glyph(kind: Glyph, size: f32, color: Color) -> El {
    let icon = match kind {
        Glyph::Venture | Glyph::Vigil | Glyph::Bbk | Glyph::Operator => return avatar(kind, size),
        Glyph::Bot => &icons::ASSISTANT,
        Glyph::Applications => &icons::APPS,
        Glyph::Studio => &icons::STUDIO,
        Glyph::HostPulse => &PULSE,
        Glyph::Inbox => &BELL,
        Glyph::Settings => &SLIDERS,
        Glyph::Downloads => &DOWNLOAD,
        Glyph::Workstation => &icons::WORKSTATION,
        Glyph::ArrowUpRight => &ARROW,
        Glyph::Play => &PLAY,
        Glyph::Stop => &STOP,
        Glyph::Back => &icons::ARROW_LEFT,
        Glyph::Close => &CLOSE,
        Glyph::Files => &icons::DATA,
        Glyph::Network => &icons::CONNECT,
        Glyph::Tools => &icons::TOOLS,
        Glyph::Plus => &icons::PLUS,
    };
    rune::icon(icon, size).color(color).inert().a11y_hidden()
}

/// A fixed hit target in either a rail or header, with native help and keyboard action.
pub fn icon_button<S: 'static>(
    key: &str,
    label: &str,
    kind: Glyph,
    active: bool,
    accent: Color,
    kit: &Kit,
    action: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let content = match kind {
        Glyph::Vigil | Glyph::Bbk | Glyph::Operator | Glyph::Bot => rune::row()
            .size(42.0, 42.0)
            .center()
            .radius(21.0)
            .fill(if active {
                accent
            } else {
                Color::WHITE.alpha(0.12)
            })
            .inert()
            .a11y_hidden()
            .child(avatar(kind, 38.0)),
        Glyph::Venture => avatar(kind, 30.0),
        _ => glyph(kind, 20.0, if active { accent } else { hex("#bccad2") }),
    };
    let action = Rc::new(action);
    let press = action.clone();
    let button = rune::row()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .help(label)
        .size(44.0, 44.0)
        .min_w(44.0)
        .min_h(44.0)
        .center()
        .radius(12.0)
        .fill(Color::WHITE.alpha(if active { 0.065 } else { 0.0 }))
        .hover(Color::WHITE.alpha(0.10))
        .press(Color::WHITE.alpha(0.16))
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .on_press_tx(move |state: &mut S, tx| press(state, tx))
        .on_key(move |state: &mut S, event, tx| {
            if !(event.key == Key::Enter || matches!(&event.key, Key::Text(s) if s == " "))
                || event.mods != Mods::default()
            {
                return false;
            }
            if !tx.key_repeat() {
                action(state, tx);
            }
            true
        })
        .child(content);
    if active {
        button.description("Selected")
    } else {
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_crop_stays_inside_the_approved_art() {
        for (kind, left) in [(Glyph::Vigil, 121.0), (Glyph::Bbk, 669.0)] {
            for (width, height, portrait) in [
                (38.0, 38.0, true),
                (235.0, 420.0, false),
                (516.0, 344.0, false),
                (1370.0, 260.0, false),
            ] {
                let (x, y, scale) = crop(kind, width, height, portrait);
                assert!(x >= left * scale - 0.001 && y >= 173.0 * scale - 0.001);
                assert!(x + width <= (left + 516.0) * scale + 0.001);
                assert!(y + height <= 517.0 * scale + 0.001);
            }
        }
    }
}
