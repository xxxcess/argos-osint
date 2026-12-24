//! Venture navigation and context controls. Workspace and package operations stay in State.

use fleetworks_ui::icons;
use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_ui::ViewPreferences;
use rune::{El, Key, Mods, Tx};
use rune_kit::Kit;

use crate::app::State;
use crate::theme;
use crate::venture::{Drawer, Tab, PRODUCTS};
use crate::views;

const CONTEXT_TABS: [Drawer; 3] = [Drawer::Inbox, Drawer::Assistant, Drawer::Services];

pub(super) fn dock_width(viewport: f32) -> f32 {
    if viewport >= 1380.0 {
        308.0
    } else {
        288.0
    }
}

pub(super) fn close_context(state: &mut State, tx: &mut Tx) {
    if let Some(mode) = state.venture.drawer.take() {
        state.host_pulse_open = false;
        if mode == Drawer::Assistant {
            state.inbox.open = false;
        }
        tx.focus("venture-inbox", tx.by_keys() || tx.focus_visible());
    }
}

fn panel_key(mode: Drawer) -> &'static str {
    match mode {
        Drawer::Inbox => "venture-context-inbox",
        Drawer::Assistant => "venture-context-assistant",
        Drawer::Services => "venture-context-services",
    }
}

fn toggle_context(state: &mut State, tx: &mut Tx) {
    if state.venture.confirm.is_some() || state.venture.review_packs {
        return;
    }
    if state.venture.drawer.is_some() {
        close_context(state, tx);
    } else {
        switch_context(state, Drawer::Inbox, tx);
        tx.focus("venture-drawer-close", tx.by_keys() || tx.focus_visible());
    }
}

fn switch_context(state: &mut State, mode: Drawer, tx: &mut Tx) {
    if state.venture.drawer == Some(mode) {
        return;
    }
    state.host_pulse_open = false;
    state.venture.drawer = Some(mode);
    if mode == Drawer::Assistant && state.inbox_available() {
        if state.inbox.tab == crate::inbox::DrawerTab::Assistant {
            state.inbox.open = true;
            state.inbox.clear_chat_popout();
            state.restore_inbox_transcript_scroll(tx);
        } else {
            state.open_general_assistant_route(tx);
        }
    } else {
        state.inbox.open = false;
        if mode == Drawer::Services {
            state.restore_inbox_services_scroll(tx);
        }
    }
}

pub(super) fn unread_notices(state: &State) -> usize {
    let applications = state
        .venture
        .preferences
        .notices
        .iter()
        .filter(|notice| !notice.read)
        .count();
    let workstation = if state.inbox_available() {
        state.inbox.unread()
    } else {
        0
    };
    applications + workstation
}

fn context_tab(state: &State, mode: Drawer, kit: &Kit) -> El {
    let unread = unread_notices(state);
    let active = state.venture.drawer == Some(mode);
    let key = panel_key(mode);
    let label = match mode {
        Drawer::Inbox if unread > 0 => format!("Inbox · {unread} unread"),
        Drawer::Inbox => "Inbox".into(),
        Drawer::Assistant => "Assistant".into(),
        Drawer::Services => "Services".into(),
    };
    let caption = if mode == Drawer::Inbox && unread > 0 {
        format!("Inbox · {unread}")
    } else {
        label.clone()
    };
    let tab = if mode == Drawer::Services {
        rune::row()
            .key(key)
            .size(36.0, 32.0)
            .min_w(36.0)
            .radius(8.0)
            .center()
            .focusable(true)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .hover(kit.c.layer_03)
            .help("Services")
            .on_press_tx(move |state: &mut State, tx| switch_context(state, mode, tx))
            .child(
                rune::icon(&icons::SERVER, 14.0)
                    .color(kit.c.icon_base)
                    .a11y_hidden(),
            )
    } else {
        fleetworks_ui::button::<State>(key, &caption, kit, move |state, tx| {
            switch_context(state, mode, tx);
        })
        .grow(1.0)
        .min_w(0.0)
    };
    let tab = tab
        .role("tab")
        .label(label)
        .tab_index(if active { 0 } else { -1 })
        .focus_selected(active)
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            let next = match &event.key {
                Key::Left | Key::Right => {
                    let index = mode as usize;
                    let len = CONTEXT_TABS.len();
                    let offset = if event.key == Key::Left { len - 1 } else { 1 };
                    CONTEXT_TABS[(index + offset) % len]
                }
                Key::Home => Drawer::Inbox,
                Key::End => Drawer::Services,
                Key::Enter => {
                    if !tx.key_repeat() {
                        switch_context(state, mode, tx);
                    }
                    return true;
                }
                Key::Text(text) if text == " " => {
                    if !tx.key_repeat() {
                        switch_context(state, mode, tx);
                    }
                    return true;
                }
                _ => return false,
            };
            switch_context(state, next, tx);
            tx.focus(panel_key(next), tx.focus_visible());
            true
        });
    if active {
        tab.fill(Destination::Home.accent().alpha(0.16))
    } else {
        tab
    }
}

pub(super) fn context_rail(state: &State, kit: &Kit, prefs: ViewPreferences) -> El {
    let unread = unread_notices(state);
    let label = if unread == 0 {
        "Inbox".to_owned()
    } else {
        format!("Inbox · {unread} unread")
    };
    let expanded = state.venture.drawer.is_some();
    let button = shell::icon_button::<State>(
        "venture-inbox",
        &label,
        Glyph::Inbox,
        expanded,
        Destination::Home.accent(),
        kit,
        toggle_context,
    )
    .expanded(expanded)
    .children((unread > 0).then(|| {
        rune::el()
            .absolute(32.0, 7.0)
            .size(8.0, 8.0)
            .radius(4.0)
            .fill(Destination::Home.accent())
            .inert()
            .a11y_hidden()
    }));
    crate::app::venture_action_rail(
        state,
        kit,
        prefs,
        crate::app::CONTEXT_RAIL_WIDTH,
        crate::app::venture_action_caption(button, "Inbox", kit),
    )
}

pub(super) fn context_panel(state: &State, body: El, mode: Drawer, width: f32, kit: &Kit) -> El {
    rune::col()
        .key("venture-context-dock")
        .role("complementary")
        .label(match mode {
            Drawer::Inbox => "Inbox",
            Drawer::Assistant => "Assistant",
            Drawer::Services => "Services",
        })
        .w(width)
        .min_w(width)
        .min_h(0.0)
        .px(12.0)
        .pb(20.0)
        .child(
            rune::el()
                .pin(Some(4.0), Some(4.0), Some(12.0), Some(12.0))
                .radius(16.0)
                .fill(theme::hex("#121a28"))
                .border(1.0, theme::hex("#263348"))
                .inert()
                .a11y_hidden(),
        )
        .child(
            rune::row()
                .center_y()
                .gap(8.0)
                .px(10.0)
                .py(10.0)
                .child(
                    shell::glyph(Glyph::Workstation, 22.0, Destination::Workstation.accent())
                        .a11y_hidden(),
                )
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(views::heading(
                            crate::readiness_cards::connect_health(state).0,
                            kit,
                        ))
                        .child(views::quiet(
                            if state.is_local_backend() {
                                "Local workstation"
                            } else {
                                "Workstation"
                            },
                            kit,
                        )),
                ),
        )
        .child(
            rune::row()
                .center_y()
                .px(8.0)
                .gap(3.0)
                .radius(9.0)
                .fill(theme::hex("#111a2a"))
                .child(
                    rune::row()
                        .role("tablist")
                        .label("Context")
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .children(CONTEXT_TABS.map(|tab| context_tab(state, tab, kit))),
                )
                .child(shell::icon_button::<State>(
                    "venture-drawer-close",
                    "Collapse context",
                    Glyph::Close,
                    false,
                    Destination::Home.accent(),
                    kit,
                    close_context,
                )),
        )
        .child(body)
        .child(
            rune::row()
                .center_y()
                .gap(6.0)
                .px(10.0)
                .py(7.0)
                .radius(8.0)
                .fill(theme::hex("#111a2a"))
                .child(views::quiet(
                    if state.is_local_backend() {
                        "Embedded companion"
                    } else if state.connected() {
                        "Gateway"
                    } else {
                        "Workstation offline"
                    },
                    kit,
                )),
        )
}

pub(super) fn tabs(state: &State, kit: &Kit) -> El {
    let downloading = PRODUCTS.iter().any(|&product| {
        let app = state.venture.app(product);
        app.paused || app.busy.is_some()
    }) || state.venture.core.paused
        || state.venture.core.busy.is_some()
        || state.venture.packs.busy();
    rune::row()
        .key("venture-tabs")
        .role("navigation")
        .label("Venture")
        .center_y()
        .gap(6.0)
        .children(
            [
                (Tab::Home, "venture-home", "Home"),
                (Tab::Apps, "venture-apps", "My apps"),
                (Tab::Downloads, "venture-downloads", "Downloads"),
            ]
            .map(|(tab, key, label)| {
                let active = state.venture.tab == tab;
                let button = fleetworks_ui::button::<State>(key, label, kit, move |state, tx| {
                    state.select_venture_tab(tab, tx)
                })
                .h(38.0)
                .px(14.0)
                .radius(8.0)
                .fill(theme::hex("#121a28"));
                if active {
                    button.description("Selected").fill(theme::hex("#25334b"))
                } else if tab == Tab::Downloads && downloading {
                    button.description("Activity in progress")
                } else {
                    button
                }
            }),
        )
}
