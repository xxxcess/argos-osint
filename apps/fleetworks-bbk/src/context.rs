//! Standalone BBK keeps work context in the authorized Workstation window.

use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_ui::{button, theme};
use rune::{col, row, text, El, Tx};

use crate::State;

pub(super) const RAIL_WIDTH: f32 = 54.0;
pub(super) const OPEN_WIDTH: f32 = 288.0;
pub(super) const DOCK_MIN_WINDOW: f32 = 1024.0;

const CLOSE: &str = "bbk-context-close";
const OFFLINE: &str = "BBK plays offline";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Inbox,
    Assistant,
}

#[derive(Clone, Copy)]
pub(super) struct Open {
    pub(super) mode: Mode,
    origin: Mode,
}

impl Open {
    pub(super) fn new(mode: Mode) -> Self {
        Self { mode, origin: mode }
    }
}

impl Mode {
    fn key(self) -> &'static str {
        match self {
            Self::Inbox => "bbk-context-inbox",
            Self::Assistant => "bbk-context-assistant",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Assistant => "Assistant",
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Inbox => Glyph::Inbox,
            Self::Assistant => Glyph::Bot,
        }
    }
}

impl State {
    pub(super) fn toggle_context(&mut self, tx: &mut Tx) {
        if self.context.is_some() {
            self.close_context(tx);
        } else {
            self.open_context(Mode::Inbox, tx);
        }
    }

    fn open_context(&mut self, mode: Mode, tx: &mut Tx) {
        if let Some(open) = &mut self.context {
            open.mode = mode;
        } else {
            self.context = Some(Open::new(mode));
            tx.focus(CLOSE, tx.by_keys() || tx.focus_visible());
        }
    }

    pub(super) fn close_context(&mut self, tx: &mut Tx) {
        if let Some(open) = self.context.take() {
            tx.focus(open.origin.key(), tx.by_keys() || tx.focus_visible());
        }
    }
}

fn mode_button(mode: Mode) -> El {
    shell::icon_button::<State>(
        mode.key(),
        mode.label(),
        mode.glyph(),
        false,
        shell::gold(),
        &theme::kit(),
        move |state, tx| state.open_context(mode, tx),
    )
    .expanded(false)
}

pub(super) fn rail() -> El {
    col()
        .w(RAIL_WIDTH)
        .min_w(RAIL_WIDTH)
        .h_full()
        .items_center()
        .justify_center()
        .gap(4.0)
        .fill(theme::hex("#080C11"))
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::divider())
        .role("complementary")
        .label("Workstation context")
        .child(
            col()
                .items_center()
                .gap(5.)
                .pb(7.)
                .radius(17.)
                .fill(theme::hex("#151E2C"))
                .border(1., theme::hex("#273B4E"))
                .children([Mode::Inbox, Mode::Assistant].map(|mode| {
                    col().items_center().child(mode_button(mode)).child(
                        text(mode.label())
                            .font(rune::TextStyle {
                                size: 9.,
                                ..theme::kit().ty.small
                            })
                            .color(theme::hex(theme::TEXT_SECONDARY))
                            .a11y_hidden(),
                    )
                })),
        )
        .child(
            row()
                .size(44.0, 44.0)
                .pin(Some(5.), None, None, Some(9.))
                .center()
                .role("status")
                .label(OFFLINE)
                .help(OFFLINE)
                .child(shell::glyph(Glyph::HostPulse, 18.0, shell::gold())),
        )
}

pub(super) fn compact_controls() -> El {
    row()
        .gap(8.)
        .children([Mode::Inbox, Mode::Assistant].map(|mode| {
            crate::landing::secondary(mode.key(), mode.label(), mode.glyph(), move |state, tx| {
                state.open_context(mode, tx);
                Ok(())
            })
            .h(36.)
            .px(7.)
            .gap(5.)
            .grow(1.)
            .min_w(0.)
            .expanded(false)
        }))
}

pub(super) fn launch_error(error: &str) -> El {
    let kit = theme::kit();
    col()
        .gap(8.0)
        .child(
            text(error)
                .font(kit.ty.body)
                .color(theme::hex(theme::STATUS_ERR))
                .wrap(),
        )
        .child(button::<State>(
            "bbk-suite-error-dismiss",
            "Dismiss",
            &kit,
            |state, _| state.suite_error = None,
        ))
}

pub(super) fn panel(mode: Mode, error: Option<&str>) -> El {
    let kit = theme::kit();
    let title = text(mode.label())
        .role("heading")
        .font(kit.ty.body_medium)
        .color(theme::hex(theme::TEXT_PRIMARY));
    let mut tabs = row().gap(6.0);
    for (tab, key) in [
        (Mode::Inbox, "bbk-context-tab-inbox"),
        (Mode::Assistant, "bbk-context-tab-assistant"),
    ] {
        tabs = tabs.child(
            button::<State>(key, tab.label(), &kit, move |state, tx| {
                state.open_context(tab, tx);
            })
            .description(if tab == mode {
                "Selected"
            } else {
                "Open panel"
            }),
        );
    }
    let body = col()
        .grow(1.0)
        .min_h(0.0)
        .gap(12.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text(match mode {
                Mode::Inbox => "Open Workstation to read your notices.",
                Mode::Assistant => "Open an eligible source in Workstation to use Assistant.",
            })
            .font(kit.ty.body)
            .color(theme::hex(theme::TEXT_SECONDARY))
            .wrap(),
        )
        .child(
            button::<State>(
                "bbk-context-workstation",
                "Open Workstation",
                &kit,
                |state, tx| state.open_suite_destination(Destination::Workstation, tx),
            )
            .self_start(),
        )
        .children(error.map(launch_error));
    col()
        .w(OPEN_WIDTH)
        .min_w(OPEN_WIDTH)
        .h_full()
        .min_h(0.0)
        .gap(14.0)
        .padding(14.0)
        .fill(theme::hex(theme::BACKGROUND))
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::divider())
        .child(
            row()
                .center_y()
                .child(title)
                .child(rune::el().grow(1.0))
                .child(shell::icon_button::<State>(
                    CLOSE,
                    "Close context",
                    Glyph::Close,
                    false,
                    shell::gold(),
                    &kit,
                    State::close_context,
                )),
        )
        .child(tabs)
        .child(body)
        .child(
            text(OFFLINE)
                .role("status")
                .font(kit.ty.small)
                .color(theme::hex(theme::TEXT_SECONDARY)),
        )
}

pub(super) fn modal(open: Open, error: Option<&str>) -> El {
    rune::el()
        .key("bbk-context-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(theme::hex(theme::BACKGROUND).alpha(0.48))
        .role("dialog")
        .label(open.mode.label())
        .focus_return(open.origin.key())
        .modal_tx(false, State::close_context)
        .child(panel(open.mode, error).pin(None, Some(0.0), Some(0.0), Some(0.0)))
}
