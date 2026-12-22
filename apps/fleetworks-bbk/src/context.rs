//! Standalone BBK keeps work context in the authorized Workstation window.

use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_ui::{button, icons, theme};
use rune::{col, row, text, El, Tx};

use crate::State;
use crate::{classic_icons, landing};

pub(super) const RAIL_WIDTH: f32 = 72.0;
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

    fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Inbox => &icons::INBOX,
            Self::Assistant => &classic_icons::SPARKLE,
        }
    }

    fn color(self) -> rune::Color {
        match self {
            Self::Inbox => theme::hex("#BBCADA"),
            Self::Assistant => theme::hex("#C8BAFA"),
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
    landing::activate(
        col()
            .size(54., 70.)
            .center()
            .gap(4.)
            .radius(16.)
            .hover(theme::hex("#263245"))
            .press(theme::hex("#101A26"))
            .child(
                rune::icon(mode.icon(), 24.)
                    .color(mode.color())
                    .a11y_hidden(),
            )
            .child(
                landing::label(mode.label(), 10., 690.)
                    .color(theme::hex(theme::TEXT_SECONDARY))
                    .a11y_hidden(),
            ),
        mode.key(),
        mode.label(),
        move |state, tx| {
            state.open_context(mode, tx);
            Ok(())
        },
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
        .role("complementary")
        .label("Workstation context")
        .child(
            col()
                .items_center()
                .gap(2.)
                .py(7.)
                .mt(-78.)
                .radius(22.)
                .fill(theme::hex("#151E2C"))
                .border(1., theme::hex("#273B4E"))
                .children([Mode::Inbox, Mode::Assistant].map(mode_button)),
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
        .gap(6.)
        .children([Mode::Inbox, Mode::Assistant].map(|mode| {
            landing::activate(
                row()
                    .h(36.)
                    .px(9.)
                    .center_y()
                    .gap(7.)
                    .grow(1.)
                    .min_w(0.)
                    .radius(9.)
                    .fill(theme::hex("#202B3B"))
                    .border(1., theme::hex("#2D3B4D"))
                    .hover(theme::hex("#2B4052"))
                    .press(theme::hex("#172331"))
                    .child(
                        rune::icon(mode.icon(), 17.)
                            .color(mode.color())
                            .a11y_hidden(),
                    )
                    .child(landing::label(mode.label(), 12., 700.).a11y_hidden()),
                mode.key(),
                mode.label(),
                move |state, tx| {
                    state.open_context(mode, tx);
                    Ok(())
                },
            )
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
