//! Venture navigation and context controls. Workspace and package operations stay in State.

use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_ui::ViewPreferences;
use rune::{El, Key, Mods, Tx};
use rune_kit::Kit;

use crate::app::State;
use crate::theme;
use crate::venture::{Drawer, Tab, PRODUCTS};
use crate::views;

pub(super) fn edge_width(viewport: f32) -> f32 {
    if viewport >= 1380.0 {
        70.0
    } else {
        54.0
    }
}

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
        tx.focus(context_key(mode), tx.by_keys() || tx.focus_visible());
    }
}

fn context_key(mode: Drawer) -> &'static str {
    match mode {
        Drawer::Inbox => "venture-inbox",
        Drawer::Assistant => "venture-assistant",
    }
}

fn panel_key(mode: Drawer) -> &'static str {
    match mode {
        Drawer::Inbox => "venture-context-inbox",
        Drawer::Assistant => "venture-context-assistant",
    }
}

fn toggle_context(state: &mut State, mode: Drawer, tx: &mut Tx) {
    if state.venture.confirm.is_some() || state.venture.review_packs {
        return;
    }
    if state.venture.drawer == Some(mode) {
        close_context(state, tx);
    } else {
        switch_context(state, mode, tx);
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
    } else if mode == Drawer::Inbox {
        state.inbox.open = false;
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

fn context_button(state: &State, mode: Drawer, in_panel: bool, kit: &Kit) -> El {
    let unread = unread_notices(state);
    let (key, label, glyph) = match mode {
        Drawer::Inbox => (
            if in_panel {
                panel_key(mode)
            } else {
                context_key(mode)
            },
            if unread == 0 {
                "Inbox".into()
            } else {
                format!("Inbox · {unread} unread")
            },
            Glyph::Inbox,
        ),
        Drawer::Assistant => (
            if in_panel {
                panel_key(mode)
            } else {
                context_key(mode)
            },
            "Assistant".into(),
            Glyph::Bot,
        ),
    };
    let active = state.venture.drawer == Some(mode);
    if in_panel {
        let caption = match (mode, unread) {
            (Drawer::Inbox, count) if count > 0 => format!("Inbox · {count}"),
            (Drawer::Inbox, _) => "Inbox".into(),
            (Drawer::Assistant, _) => "Assistant".into(),
        };
        let tab = fleetworks_ui::button::<State>(key, &caption, kit, move |state, tx| {
            switch_context(state, mode, tx);
        })
        .role("tab")
        .label(label)
        .tab_index(if active { 0 } else { -1 })
        .focus_selected(active)
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            let next = match &event.key {
                Key::Left | Key::Right => match mode {
                    Drawer::Inbox => Drawer::Assistant,
                    Drawer::Assistant => Drawer::Inbox,
                },
                Key::Home => Drawer::Inbox,
                Key::End => Drawer::Assistant,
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
        })
        .grow(1.0)
        .min_w(0.0);
        return if active {
            tab.fill(Destination::Home.accent().alpha(0.16))
        } else {
            tab
        };
    }
    let button = shell::icon_button::<State>(
        key,
        &label,
        glyph,
        active,
        Destination::Home.accent(),
        kit,
        move |state, tx| toggle_context(state, mode, tx),
    )
    .expanded(active)
    .children((mode == Drawer::Inbox && unread > 0).then(|| {
        rune::el()
            .absolute(32.0, 7.0)
            .size(8.0, 8.0)
            .radius(4.0)
            .fill(Destination::Home.accent())
            .inert()
            .a11y_hidden()
    }));
    rune::col().items_center().gap(2.0).child(button).child(
        rune::text(match mode {
            Drawer::Inbox => "Inbox",
            Drawer::Assistant => "Assistant",
        })
        .font(kit.ty.small)
        .color(kit.c.text_muted)
        .a11y_hidden(),
    )
}

pub(super) fn context_rail(state: &State, width: f32, kit: &Kit, prefs: ViewPreferences) -> El {
    rune::col()
        .key("venture-context-rail")
        .role("complementary")
        .label("Venture context")
        .w(width)
        .min_w(width)
        .h_full()
        .py(8.0)
        .items_center()
        .child(rune::el().grow(1.0))
        .child(
            rune::col()
                .items_center()
                .gap(5.0)
                .px(5.0)
                .py(8.0)
                .radius(18.0)
                .fill(theme::hex("#131b2b"))
                .child(context_button(state, Drawer::Inbox, false, kit))
                .child(context_button(state, Drawer::Assistant, false, kit)),
        )
        .child(rune::el().grow(1.0))
        .child(crate::app::host_pulse(state, kit, prefs))
}

pub(super) fn context_panel(
    state: &State,
    body: El,
    mode: Drawer,
    width: f32,
    kit: &Kit,
    prefs: ViewPreferences,
) -> El {
    rune::col()
        .key("venture-context-dock")
        .role("complementary")
        .label(match mode {
            Drawer::Inbox => "Inbox",
            Drawer::Assistant => "Assistant",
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
                        .child(context_button(state, Drawer::Inbox, true, kit))
                        .child(context_button(state, Drawer::Assistant, true, kit)),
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
                .child(crate::app::host_pulse(state, kit, prefs))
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

pub(super) fn header(
    state: &State,
    kit: &Kit,
    inset: f32,
    height: f32,
    destination: Destination,
) -> El {
    let (title, glyph) = match destination {
        Destination::Bbk => ("BBK", Glyph::Bbk),
        Destination::Vigil => ("Vigil", Glyph::Vigil),
        _ => ("Venture", Glyph::Applications),
    };
    rune::row()
        .key("venture-header")
        .gap(10.0)
        .px(18.0)
        .pl(inset + 18.0)
        .center_y()
        .w_full()
        .h(if height < 580.0 { 52.0 } else { 68.0 })
        .child(shell::glyph(glyph, 24.0, destination.accent()))
        .child(views::task_heading(title, kit))
        .child(rune::el().grow(1.0).h_full().window_drag())
        .child(
            shell::icon_button::<State>(
                "open-workstation-settings",
                "Settings",
                Glyph::Settings,
                state.settings_open,
                Destination::Home.accent(),
                kit,
                |state, _| {
                    state.host_pulse_open = false;
                    state.open_workstation_settings();
                },
            )
            .fill(theme::hex("#151e2d"))
            .radius(10.0),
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
        .px(20.0)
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
