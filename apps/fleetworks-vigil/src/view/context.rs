//! Context controls for a window that has no authorized Inbox or Assistant provider.

use fleetworks_ui::shell::{self, Glyph};
use rune::{El, ScrollSpec};

use super::{button, hex, kicker, kit, note, panel, row, stack, title, BACKGROUND, TEXT_SECONDARY};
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
    let mut rail = rune::col()
        .key("watch-context-rail")
        .w(RAIL_WIDTH)
        .min_w(RAIL_WIDTH)
        .h_full()
        .items_center()
        .py(8.0)
        .gap(5.0)
        .fill(hex("#080C11"))
        .border_sides([0.0, 0.0, 0.0, 1.0], hex("#233037"));
    for (mode, glyph) in [
        (ContextMode::Inbox, Glyph::Inbox),
        (ContextMode::Assistant, Glyph::Bot),
    ] {
        rail = rail.child(shell::icon_button::<WatchState>(
            mode.key(),
            name(mode),
            glyph,
            false,
            shell::mint(),
            &kit(),
            move |s, tx| s.toggle_context(mode, compact, tx),
        ));
    }
    rail.child(rune::el().grow(1.0)).child(
        rune::row()
            .size(44.0, 44.0)
            .center()
            .role("status")
            .label(readiness(state))
            .help(readiness(state))
            .child(shell::glyph(Glyph::HostPulse, 18.0, shell::mint())),
    )
}

pub(super) fn pane(state: &WatchState, mode: ContextMode, compact: bool, width: f32) -> El {
    let mut tabs = row();
    for tab in [ContextMode::Inbox, ContextMode::Assistant] {
        let selected = tab == mode;
        tabs = tabs.child(
            button(tab_key(tab), name(tab), move |s, tx| {
                if !selected {
                    s.toggle_context(tab, compact, tx);
                }
            })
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
                panel()
                    .gap(2.0)
                    .child(title(&selected.subject))
                    .child(note(format!("Observation #{}", selected.id))),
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
            .child(note("No authorized thread attached").color(hex(TEXT_SECONDARY)));
    } else {
        body = body.child(note(explanation)).child(
            button("watch-context-workstation", "Open Workstation", |s, _| {
                s.venture(Action::Workstation)
            })
            .self_start(),
        );
    }
    stack()
        .key("watch-context-pane")
        .w(width)
        .min_w(width)
        .h_full()
        .padding(14.0)
        .fill(hex("#121822"))
        .border_sides([0.0, 0.0, 0.0, 1.0], hex("#233037"))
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
        .child(note(readiness(state)).role("status"))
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
