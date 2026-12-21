//! Keep navigation fixed while the selected application or drawer scrolls.

use fleetworks_launch::Action;
use fleetworks_ui::shell::{self, Glyph};
use fleetworks_ui::ViewPreferences;
use rune::{Color, El, Tx};
use rune_kit::Kit;

use super::{home, open_hub};
use crate::app::State;
use crate::theme;
use crate::venture::{name, Drawer, PRODUCTS};
use crate::workspace_navigation::WorkspaceRoute;
use crate::workstation_settings::SettingsSection;

fn applications(state: &mut State, tx: &mut Tx) {
    state.venture.hub = None;
    state.venture.confirm = None;
    state.venture.drawer = None;
    state.venture.review_packs = false;
    state.host_pulse_open = false;
    tx.scroll_to("venture-main", 0.0, 0.0);
}

pub(super) fn studio(state: &mut State, tx: &mut Tx) {
    state.return_to_workstation(tx);
    if !state.startup.active() {
        state.open_workspace_route(WorkspaceRoute::Studio, tx);
    }
}

fn toggle(state: &mut State, drawer: Drawer, tx: &mut Tx) {
    state.host_pulse_open = false;
    state.venture.confirm = None;
    state.venture.review_packs = false;
    state.venture.drawer = (state.venture.drawer != Some(drawer)).then_some(drawer);
    let focus = match state.venture.drawer {
        Some(_) => "venture-drawer-close",
        None if drawer == Drawer::Inbox => "venture-inbox",
        None => "venture-downloads",
    };
    tx.scroll_to("venture-main", 0.0, 0.0);
    tx.focus(focus, tx.by_keys() || tx.focus_visible());
}

pub(super) fn close_drawer(drawer: Drawer, kit: &Kit) -> El {
    shell::icon_button::<State>(
        "venture-drawer-close",
        "Close drawer",
        Glyph::Close,
        false,
        shell::mint(),
        kit,
        move |state, tx| toggle(state, drawer, tx),
    )
}

fn indicator(control: El, visible: bool, color: Color) -> El {
    control.children(visible.then(|| {
        rune::el()
            .absolute(30.0, 5.0)
            .size(10.0, 10.0)
            .radius(5.0)
            .fill(color)
            .inert()
            .a11y_hidden()
    }))
}

pub(super) fn rail(state: &State, kit: &Kit, width: f32, inset: f32, accent: Color) -> El {
    let active = state.venture.hub.is_none() && state.venture.drawer.is_none();
    let top = if inset > 0.0 { 36.0 } else { 15.0 };
    let mut rail = rune::col()
        .w(width)
        .min_w(width)
        .h_full()
        .items_center()
        .pt(top)
        .pb(16.0)
        .gap(18.0)
        .fill(theme::hex("#080C11"))
        .children(active.then(|| {
            rune::el()
                .absolute(0.0, top + 9.0)
                .size(3.0, 26.0)
                .fill(accent)
                .inert()
                .a11y_hidden()
        }))
        .child(shell::icon_button::<State>(
            "venture-brand",
            "Venture home",
            Glyph::Venture,
            active,
            accent,
            kit,
            applications,
        ))
        .child(rune::el().size(30.0, 1.0).fill(theme::divider()));
    for product in PRODUCTS {
        let label = if state.venture.app(product).installed {
            format!("Open {}", name(product))
        } else {
            format!("{} details", name(product))
        };
        rail = rail.child(shell::icon_button::<State>(
            &format!("quick-{}", name(product)),
            &label,
            home::glyph(product),
            state.venture.hub == Some(product) && state.venture.drawer.is_none(),
            home::accent(product),
            kit,
            move |state, tx| {
                state.venture.featured = Some(product);
                if state.venture.app(product).installed {
                    state.launch_app(product, Action::Open, None);
                } else {
                    open_hub(state, product, tx);
                }
            },
        ));
    }
    let downloading = PRODUCTS.iter().any(|&product| {
        let app = state.venture.app(product);
        app.paused || app.busy.is_some()
    });
    let expanded = state.venture.drawer == Some(Drawer::Downloads);
    let label = if downloading {
        "Downloads · Activity in progress"
    } else {
        "Downloads"
    };
    rail.child(shell::icon_button::<State>(
        "venture-workstation",
        "Workstation",
        Glyph::Workstation,
        false,
        accent,
        kit,
        State::return_to_workstation,
    ))
    .child(rune::el().grow(1.0))
    .child(indicator(
        shell::icon_button::<State>(
            "venture-downloads",
            label,
            Glyph::Downloads,
            expanded,
            accent,
            kit,
            |state, tx| toggle(state, Drawer::Downloads, tx),
        )
        .expanded(expanded),
        downloading,
        accent,
    ))
}

pub(super) fn header(
    state: &State,
    kit: &Kit,
    prefs: ViewPreferences,
    inset: f32,
    height: f32,
    accent: Color,
) -> El {
    let expanded = state.venture.drawer == Some(Drawer::Inbox);
    let unread = state
        .venture
        .preferences
        .notices
        .iter()
        .filter(|notice| !notice.read)
        .count();
    let label = if unread == 0 {
        "Inbox".into()
    } else {
        format!("Inbox · {unread} unread")
    };
    let studio_label = if state.startup.active() {
        "Set up Workstation for Studio"
    } else {
        "Open Studio"
    };
    rune::row()
        .key("venture-header")
        .gap(4.0)
        .px(18.0)
        .pl(inset + 18.0)
        .center_y()
        .w_full()
        .h(if height < 580.0 { 60.0 } else { 75.0 })
        .child(shell::icon_button::<State>(
            "venture-home",
            "Applications",
            Glyph::Applications,
            false,
            accent,
            kit,
            applications,
        ))
        .child(shell::icon_button::<State>(
            "venture-open-studio",
            studio_label,
            Glyph::Studio,
            false,
            accent,
            kit,
            studio,
        ))
        .child(rune::el().grow(1.0).h_full().window_drag())
        .child(crate::app::host_pulse(state, kit, prefs))
        .child(indicator(
            shell::icon_button::<State>(
                "venture-inbox",
                &label,
                Glyph::Inbox,
                expanded,
                accent,
                kit,
                |state, tx| toggle(state, Drawer::Inbox, tx),
            )
            .expanded(expanded),
            unread > 0,
            accent,
        ))
        .child(shell::icon_button::<State>(
            "open-workstation-settings",
            "Settings",
            Glyph::Settings,
            false,
            accent,
            kit,
            |state, _| state.open_workstation_settings(),
        ))
        .child(indicator(
            shell::icon_button::<State>(
                "venture-profile",
                "Profile settings",
                Glyph::Operator,
                false,
                accent,
                kit,
                |state, _| {
                    state.select_settings_section(SettingsSection::General);
                    state.open_workstation_settings();
                },
            ),
            state.connected(),
            theme::StatusTone::Ok.fg(),
        ))
}
