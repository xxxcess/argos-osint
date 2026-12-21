//! The cover uses the same authorized snapshot as the activity list. Its first
//! three rows replace those entries on page one, keeping one opener per record.
use fleetworks_contracts::watch::{Kind, Observation};
use fleetworks_ui::shell::{self, Glyph};
use rune::{El, Key, Mods, TextStyle, Tx};

use super::{
    hex, kit, note, request, title, Action, Confirm, Screen, WatchState, WindowReply,
    WindowRequest, STATUS_WARN, TEXT_PRIMARY, TEXT_SECONDARY,
};

pub(super) const RECENT: usize = 3;

fn action(
    element: El,
    key: &str,
    label: &str,
    activate: impl Fn(&mut WatchState, &mut Tx) + 'static,
) -> El {
    let press = std::rc::Rc::new(activate);
    let keyboard = press.clone();
    element
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .focus_ring(2.0, 2.0, shell::mint())
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(move |s: &mut WatchState, tx| press(s, tx))
        .on_key(move |s: &mut WatchState, event, tx| {
            if event.mods != Mods::default()
                || !(event.key == Key::Enter || matches!(&event.key,Key::Text(s) if s==" "))
            {
                return false;
            }
            if !tx.key_repeat() {
                keyboard(s, tx);
            }
            true
        })
}

fn primary(
    key: &str,
    caption: &str,
    glyph: Glyph,
    activate: impl Fn(&mut WatchState, &mut Tx) + 'static,
) -> El {
    let ink = hex("#06181D");
    let body = rune::row()
        .h(46.0)
        .px(17.0)
        .center()
        .gap(10.0)
        .self_start()
        .fill(shell::mint())
        .hover(hex("#97FFF1"))
        .press(hex("#54CDBF"))
        .radius(7.0)
        .child(shell::glyph(glyph, 18.0, ink).a11y_hidden())
        .child(
            rune::text(caption.to_owned())
                .font(TextStyle::new(14.0, 700.0))
                .color(ink),
        );
    action(body, key, caption, activate)
}

pub(super) fn monitoring(state: &WatchState, reply: &WindowReply, compact: bool) -> Option<El> {
    if reply.owned {
        let stop = |s: &mut WatchState, _: &mut Tx| s.send(WindowRequest::Stop);
        return Some(if compact {
            shell::icon_button::<WatchState>(
                "watch-stop",
                "Stop Vigil",
                Glyph::Stop,
                false,
                shell::mint(),
                &kit(),
                stop,
            )
        } else {
            primary("watch-stop", "Stop Vigil", Glyph::Stop, stop)
        });
    }
    if reply.maintenance
        && state.retain_history
        && !reply.snapshot.enabled
        && (state.files || state.network)
    {
        return Some(if compact {
            shell::icon_button::<WatchState>(
                "watch-start",
                "Start Vigil",
                Glyph::Play,
                false,
                shell::mint(),
                &kit(),
                request(Confirm::Scope),
            )
        } else {
            primary(
                "watch-start",
                "Start Vigil",
                Glyph::Play,
                request(Confirm::Scope),
            )
        });
    }
    None
}

struct Cover {
    width: f32,
    height: f32,
    compact: bool,
}

impl Cover {
    fn new(width: f32, height: f32) -> Self {
        let compact = width < 720.0;
        Self {
            width: (width * if compact { 0.51 } else { 0.58 }).round(),
            height: height.clamp(290.0, 350.0),
            compact,
        }
    }
    fn split(&self, cover: El, aside: El) -> El {
        rune::row()
            .w_full()
            .items_start()
            .gap(if self.compact { 14.0 } else { 22.0 })
            .child(cover)
            .child(aside.w(0.0).min_w(0.0).grow(1.0))
    }
    fn render(&self, status: &str, caption: &str, button: Option<El>) -> El {
        let pad = if self.compact { 17.0 } else { 30.0 };
        let size = (self.width * 0.103).clamp(34.0, 58.0);
        let mut content = rune::col()
            .size(self.width, self.height)
            .padding(pad)
            .items_start()
            .justify_end()
            .gap(9.0)
            .child(
                rune::text("LOCAL SECURITY AWARENESS")
                    .font(TextStyle {
                        tracking: 1.6,
                        ..TextStyle::new(11.0, 700.0)
                    })
                    .color(shell::mint()),
            )
            .child(
                rune::text(status.to_owned())
                    .font(TextStyle {
                        tracking: -size * 0.043,
                        line_height: size * 1.08,
                        ..TextStyle::new(size, 750.0)
                    })
                    .role("heading")
                    .color(hex("#F6FBFC")),
            )
            .child(
                rune::text(caption.to_owned())
                    .font(TextStyle::new(14.0, 500.0))
                    .wrap_anywhere()
                    .color(hex("#E1ECF2")),
            );
        if let Some(button) = button {
            content = content.child(rune::el().h(6.0)).child(button);
        }
        rune::col()
            .key("watch-cover")
            .size(self.width, self.height)
            .radius(13.0)
            .fill(hex("#07191D"))
            .child(
                shell::hero(Glyph::Vigil, self.width, self.height)
                    .absolute(0.0, 0.0)
                    .inert()
                    .a11y_hidden(),
            )
            .child(content)
    }
}

fn recent(record: &Observation, compact: bool) -> El {
    let key = format!("watch-observation-{}", record.id);
    let id = record.id;
    let opener = key.clone();
    let timestamp = i64::try_from(record.at_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| t.format("%H:%M UTC").to_string())
        .unwrap_or_else(|| "Time unavailable".to_owned());
    let status = match (&record.warning, record.reviewed) {
        (Some(_), false) => "Needs review",
        (Some(_), true) => "Reviewed",
        _ => "Recorded",
    };
    let caption = format!("{timestamp} · {status}");
    let tone = if record.warning.is_some() && !record.reviewed {
        STATUS_WARN
    } else {
        TEXT_SECONDARY
    };
    let pair = rune::col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            rune::text(record.subject.clone())
                .font(TextStyle::new(15.0, 680.0))
                .color(hex("#F3F8F8"))
                .truncate(),
        )
        .child(
            rune::text(caption.clone())
                .font(TextStyle::new(12.0, 460.0))
                .color(hex(tone))
                .truncate(),
        );
    let portrait = match record.kind {
        Kind::File | Kind::Removed => Glyph::Files,
        Kind::Interface | Kind::Socket => Glyph::Network,
        Kind::Lookup => Glyph::Tools,
        Kind::Request | Kind::Gap => Glyph::Vigil,
    };
    let item = rune::row()
        .w_full()
        .min_w(0.0)
        .h(if compact { 61.0 } else { 72.0 })
        .px(4.0)
        .center_y()
        .gap(if compact { 7.0 } else { 12.0 })
        .hover(hex("#153137"))
        .press(hex("#204448"))
        .border_sides([0.0, 0.0, 1.0, 0.0], hex("#29363D"))
        .child(shell::avatar(portrait, if compact { 30.0 } else { 38.0 }).a11y_hidden())
        .child(pair)
        .child(shell::glyph(Glyph::ArrowUpRight, 16.0, hex(TEXT_PRIMARY)).a11y_hidden());
    action(
        item,
        &key,
        &format!("Investigate #{id} · {} · {caption}", record.subject),
        move |s, tx| s.investigate(id, opener.clone(), tx),
    )
}

pub(super) fn connected(
    state: &WatchState,
    reply: &WindowReply,
    rows: &[&Observation],
    size: [f32; 2],
) -> El {
    let cover = Cover::new(size[0], size[1]);
    let status = if reply.snapshot.enabled {
        "Observing"
    } else {
        "Stopped"
    };
    let hero = cover.render(
        status,
        &reply.snapshot.status,
        monitoring(state, reply, false),
    );
    let mut aside = rune::col()
        .pt(8.0)
        .gap(0.0)
        .child(
            title(if state.warnings_only {
                "Recent warnings"
            } else {
                "Recent observations"
            })
            .font(TextStyle::new(
                if cover.compact { 17.0 } else { 21.0 },
                700.0,
            )),
        )
        .child(rune::el().h(10.0));
    if rows.is_empty() {
        aside = aside.child(note(if state.warnings_only {
            "No matching warnings."
        } else {
            "No observations retained."
        }));
    }
    for record in rows.iter().take(RECENT) {
        aside = aside.child(recent(record, cover.compact));
    }
    aside = aside.child(rune::el().h(20.0)).child(primary(
        "watch-home-studio",
        "Vigil Studio",
        Glyph::Studio,
        |s, tx| {
            s.back.clear();
            s.open(Screen::Patterns, None, tx);
            tx.focus("watch-studio", tx.focus_visible());
        },
    ));
    cover.split(hero, aside)
}

pub(super) fn disconnected(state: &WatchState, size: [f32; 2]) -> El {
    let cover = Cover::new(size[0], size[1]);
    let (status, caption, button) = if state.unregistered {
        (
            "Offline",
            "Monitoring is off",
            Some(primary(
                "watch-venture",
                "Return to Venture",
                Glyph::ArrowUpRight,
                |s, _| s.venture(Action::Home),
            )),
        )
    } else if state.snapshot_expired || state.stale() {
        (
            "Stale",
            "The last activity status expired. Refresh to check current coverage.",
            Some(primary(
                "watch-retry",
                "Refresh status",
                Glyph::Back,
                |s, _| s.send(WindowRequest::Status),
            )),
        )
    } else if state.failed {
        (
            "Offline",
            "Registered connection unavailable",
            Some(primary("watch-retry", "Retry", Glyph::Back, |s, _| {
                s.send(WindowRequest::Status)
            })),
        )
    } else {
        ("Connecting", "Checking this workspace’s access…", None)
    };
    let aside = if state.unregistered {
        rune::col().gap(13.0).pt(8.0)
            .child(title("Connect through Venture"))
            .child(note("Vigil can trace file changes and network activity. This window collects nothing and cannot read saved observations."))
            .child(note("1. Open Workstation in Venture and start Embedded."))
            .child(note("2. Register the workspace, then launch Vigil again from Venture."))
            .child(note("Monitoring starts only after you review and confirm the scope in Vigil."))
    } else {
        rune::col().gap(12.0).pt(8.0)
            .child(title("Workspace access"))
            .child(note("Open Venture, connect the matching Embedded workspace and check activity access. Collection requires fresh confirmation after a disconnect."))
            .child(super::button("watch-open-workstation", "Open Workstation", |s, _| {
                s.venture(Action::Workstation);
            }).self_start())
    };
    cover.split(cover.render(status, caption, button), aside)
}
