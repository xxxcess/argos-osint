//! Context controls for a window that has no authorized Inbox or Assistant provider.

use fleetworks_ui::shell::{self, Glyph};
use rune::{El, ScrollSpec, TextStyle};

use super::{
    button, hex, kicker, kit, note, row, stack, title, BACKGROUND, CARD_EDGE, MINT, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::{Action, ContextMode, WatchState};

pub(super) const RAIL_WIDTH: f32 = 54.0;
pub(super) const OPEN_WIDTH: f32 = 288.0;

fn name(mode: ContextMode) -> &'static str {
    match mode {
        ContextMode::Inbox => "Inbox",
        ContextMode::Assistant => "Assistant",
    }
}

fn tab_key(mode: ContextMode) -> &'static str {
    match mode {
        ContextMode::Inbox => "watch-context-tab-inbox",
        ContextMode::Assistant => "watch-context-tab-assistant",
    }
}

fn readiness(state: &WatchState) -> &'static str {
    if state.snapshot_expired || state.stale() {
        "Activity status is stale"
    } else if state.unregistered {
        "Workspace unregistered"
    } else if state.failed {
        "Embedded connection unavailable"
    } else if let Some(reply) = &state.reply {
        if reply.snapshot.enabled {
            "Monitoring active"
        } else {
            "Monitoring stopped"
        }
    } else {
        "Checking workspace access"
    }
}

pub(super) fn rail(state: &WatchState, compact: bool) -> El {
    let mut links = rune::col()
        .w(50.0)
        .items_center()
        .py(5.0)
        .gap(5.0)
        .radius(24.0)
        .fill(hex("#151E2B"))
        .border(1.0, hex(CARD_EDGE));
    for (mode, icon, ink) in [
        (
            ContextMode::Inbox,
            &fleetworks_ui::icons::INBOX,
            TEXT_SECONDARY,
        ),
        (
            ContextMode::Assistant,
            &fleetworks_ui::icons::ASSISTANT,
            "#C8B9FA",
        ),
    ] {
        let body = rune::col()
            .size(46.0, if compact { 48.0 } else { 62.0 })
            .center()
            .gap(4.0)
            .radius(20.0)
            .hover(hex("#233445"))
            .press(hex("#2A4050"))
            .child(rune::icon(icon, 22.0).color(hex(ink)).a11y_hidden())
            .children((!compact).then(|| {
                rune::text(name(mode))
                    .font(TextStyle::new(9.0, 650.0))
                    .color(hex(TEXT_SECONDARY))
                    .a11y_hidden()
            }));
        links = links.child(super::home::action(
            body,
            mode.key(),
            name(mode),
            move |s, tx| s.toggle_context(mode, compact, tx),
        ));
    }
    let status = rune::row()
        .size(40.0, 40.0)
        .center()
        .role("status")
        .label(readiness(state))
        .help(readiness(state))
        .child(shell::glyph(Glyph::HostPulse, 18.0, shell::mint()));
    rune::col()
        .key("watch-context-rail")
        .w(RAIL_WIDTH)
        .min_w(RAIL_WIDTH)
        .h_full()
        .items_center()
        .child(
            rune::col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .center()
                .child(links),
        )
        .child(status)
}

pub(super) fn pane(state: &WatchState, mode: ContextMode, compact: bool, width: f32) -> El {
    let mut tabs = row();
    for tab in [ContextMode::Inbox, ContextMode::Assistant] {
        let selected = tab == mode;
        tabs = tabs.child(
            super::home::action(
                rune::row()
                    .w(0.0)
                    .grow(1.0)
                    .min_h(38.0)
                    .center()
                    .radius(7.0)
                    .fill(hex(if selected { "#283549" } else { "#131D2A" }))
                    .hover(hex("#303F54"))
                    .child(super::label(name(tab), TEXT_PRIMARY).font(TextStyle::new(13.0, 650.0))),
                tab_key(tab),
                name(tab),
                move |s, tx| {
                    if !selected {
                        s.toggle_context(tab, compact, tx);
                    }
                },
            )
            .description(if selected { "Selected" } else { "Open panel" }),
        );
    }
    let explanation = match mode {
        ContextMode::Inbox => "Open Workstation to review your Inbox for this workspace.",
        ContextMode::Assistant => {
            "For help with a finding, open its observation in Workstation Studio."
        }
    };
    let mut body = stack().grow(1.0).min_h(0.0).scroll(ScrollSpec {
        stick_bottom: false,
    });
    if let Some(selected) = (mode == ContextMode::Assistant)
        .then(|| state.selected.and_then(|id| state.record(id)))
        .flatten()
    {
        body = body
            .child(kicker("SELECTED OBSERVATION", "#C8B9FA"))
            .child(
                row()
                    .padding(11.0)
                    .radius(8.0)
                    .fill(hex("#232F40"))
                    .child(super::icon_tile(Glyph::Vigil, MINT, "#233D48", 31.0))
                    .child(
                        stack()
                            .w(0.0)
                            .grow(1.0)
                            .gap(2.0)
                            .child(super::label(&selected.subject, TEXT_PRIMARY))
                            .child(note(format!("Observation #{}", selected.id))),
                    ),
            )
            .child(note(explanation))
            .child(super::home::primary(
                "watch-context-studio",
                "Open in Studio",
                Glyph::ArrowUpRight,
                |s, _| {
                    s.venture(Action::Studio);
                },
            ))
            .child(super::badge(
                "No authorized thread attached",
                TEXT_SECONDARY,
                "#232F40",
            ));
    } else {
        body = body.child(note(explanation)).child(
            button("watch-context-workstation", "Open Workstation", |s, _| {
                s.venture(Action::Workstation)
            })
            .self_start(),
        );
    }
    let panel = stack()
        .key("watch-context-pane")
        .h_full()
        .padding(14.0)
        .fill(hex("#131D2A"))
        .radius(if compact { 0.0 } else { 15.0 })
        .border(1.0, hex(CARD_EDGE))
        .child(
            rune::row()
                .center_y()
                .child(title(name(mode)))
                .child(rune::el().grow(1.0))
                .child(shell::icon_button::<WatchState>(
                    "watch-dock-close",
                    "Collapse panel",
                    Glyph::Close,
                    false,
                    shell::mint(),
                    &kit(),
                    WatchState::dismiss_context,
                )),
        )
        .child(tabs)
        .child(body)
        .child(
            row()
                .pt(10.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], hex(CARD_EDGE))
                .child(shell::glyph(Glyph::HostPulse, 16.0, shell::mint()))
                .child(note(readiness(state)).role("status")),
        );
    rune::col()
        .w(width)
        .min_w(width)
        .h_full()
        .px(if compact { 0.0 } else { 8.0 })
        .pb(if compact { 0.0 } else { 14.0 })
        .child(panel)
}

pub(super) fn sheet(state: &WatchState, mode: ContextMode) -> El {
    rune::row()
        .key("watch-context-sheet")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_end()
        .fill(hex(BACKGROUND).alpha(0.54))
        .role("dialog")
        .label(name(mode))
        .focus_return(mode.key())
        .modal_tx(false, WatchState::dismiss_context)
        .child(pane(state, mode, true, OPEN_WIDTH))
}
