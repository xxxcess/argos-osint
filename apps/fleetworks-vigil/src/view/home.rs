//! The cover uses the same authorized snapshot as the activity list. Its first
//! three rows replace those entries on page one, keeping one opener per record.
use fleetworks_contracts::watch::{Kind, Observation};
use fleetworks_ui::shell::{self, Glyph};
use rune::{El, Key, Mods, TextStyle, Tx};

use super::{
    hex, kit, note, panel, request, title, Action, Confirm, Screen, WatchState, WindowReply,
    WindowRequest, CARD_EDGE, MINT, STATUS_WARN, SURFACE_RAISED, TEXT_PRIMARY, TEXT_SECONDARY,
};

pub(super) const RECENT: usize = 3;

pub(super) fn action(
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

pub(super) fn primary(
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

pub(super) fn secondary(
    key: &str,
    caption: &str,
    glyph: Glyph,
    activate: impl Fn(&mut WatchState, &mut Tx) + 'static,
) -> El {
    action(
        rune::row()
            .min_h(42.0)
            .px(14.0)
            .gap(10.0)
            .center()
            .radius(8.0)
            .fill(hex("#1A2735"))
            .border(1.0, hex(CARD_EDGE))
            .hover(hex("#253D4D"))
            .press(hex("#2B4855"))
            .child(super::label(caption, TEXT_PRIMARY).font(TextStyle::new(13.0, 650.0)))
            .child(shell::glyph(glyph, 15.0, hex(MINT))),
        key,
        caption,
        activate,
    )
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
            secondary("watch-stop", "Stop Vigil", Glyph::Stop, stop)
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
            width: if compact {
                (width * 0.51).round()
            } else {
                width
            },
            height: if compact {
                height.clamp(290.0, 350.0)
            } else {
                220.0
            },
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
        let pad = if self.compact { 17.0 } else { 22.0 };
        let size = if self.compact {
            (self.width * 0.103).clamp(34.0, 58.0)
        } else {
            42.0
        };
        let mut content = rune::col()
            .size(
                if self.compact {
                    self.width
                } else {
                    self.width * 0.58
                },
                self.height,
            )
            .padding(pad)
            .items_start()
            .justify_end()
            .gap(9.0)
            .child(
                rune::text("LOCAL ACTIVITY")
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
            .clip_rounded(13.0)
            .fill(hex(SURFACE_RAISED))
            .border(1.0, hex("#263947"))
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
        .h(if compact { 61.0 } else { 52.0 })
        .px(4.0)
        .center_y()
        .gap(if compact { 7.0 } else { 12.0 })
        .hover(hex("#153137"))
        .press(hex("#204448"))
        .border_sides([0.0, 0.0, 1.0, 0.0], hex("#29363D"))
        .child(shell::avatar(portrait, if compact { 30.0 } else { 38.0 }).a11y_hidden())
        .child(pair)
        .children(
            (!compact && record.warning.is_some() && !record.reviewed)
                .then(|| note(format!("Investigate #{id}")).color(shell::mint())),
        )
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
    overview: El,
) -> El {
    let cover = Cover::new(size[0], size[1]);
    let (status, caption) = if reply.snapshot.enabled {
        (
            if cover.compact {
                "Observing"
            } else {
                "Monitoring active"
            },
            if reply.owned {
                "Scoped observations are collected every five seconds."
            } else {
                reply.snapshot.status.as_str()
            },
        )
    } else {
        (
            "Stopped",
            "Monitoring is off. Retained history is available.",
        )
    };
    let hero = cover.render(status, caption, monitoring(state, reply, false));
    let heading = title(if state.warnings_only {
        "Recent warnings"
    } else {
        "Recent observations"
    });
    let open_studio = |s: &mut WatchState, tx: &mut Tx| {
        s.back.clear();
        s.open(Screen::Patterns, None, tx);
        tx.focus("watch-studio", tx.focus_visible());
    };
    let mut aside = if cover.compact {
        rune::col()
            .pt(8.0)
            .gap(4.0)
            .child(heading.font(TextStyle::new(17.0, 700.0)))
    } else {
        panel().gap(4.0).child(
            super::row()
                .child(heading)
                .child(rune::el().grow(1.0))
                .child(super::button(
                    "watch-home-studio",
                    "Vigil Studio",
                    open_studio,
                )),
        )
    };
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
    if cover.compact {
        aside = aside.child(rune::el().h(12.0)).child(primary(
            "watch-home-studio",
            "Vigil Studio",
            Glyph::Studio,
            open_studio,
        ));
        super::stack()
            .child(cover.split(hero, aside))
            .child(overview)
    } else {
        super::stack()
            .gap(14.0)
            .child(hero)
            .child(overview)
            .child(aside)
    }
}

pub(super) fn disconnected(state: &WatchState, size: [f32; 2]) -> El {
    let mut cover = Cover::new(size[0], size[1]);
    if !cover.compact {
        cover.height = 288.0;
    }
    let (status, caption, button) = if state.unregistered {
        (
            "Offline",
            if cover.compact {
                "Monitoring is off"
            } else {
                "Monitoring is off.\nThis window collects nothing and cannot read saved observations."
            },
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
        panel()
            .gap(15.0)
            .child(title("Connect through Venture"))
            .children(
                cover.compact.then(|| {
                    note("This window collects nothing and cannot read saved observations.")
                }),
            )
            .child(step(
                1,
                "Start Embedded",
                "Use an installation that includes the companion backend.",
            ))
            .child(step(
                2,
                "Register the workspace",
                "Launch Vigil again after authorization is available.",
            ))
            .child(step(
                3,
                "Review scope",
                "Confirm the selected files or network sources before monitoring starts.",
            ))
    } else {
        panel()
            .child(title("Workspace access"))
            .child(note("Open Venture, connect the matching Embedded workspace and check activity access. Collection requires fresh confirmation after a disconnect."))
    };
    let workstation = secondary(
        "watch-open-workstation",
        "Open Workstation",
        Glyph::ArrowUpRight,
        |s, _| {
            s.venture(Action::Workstation);
        },
    );
    let aside = aside.child(if cover.compact {
        workstation.self_start()
    } else {
        workstation.self_end()
    });
    let hero = cover.render(status, caption, button);
    if cover.compact {
        cover.split(hero, aside)
    } else {
        super::stack()
            .gap(14.0)
            .child(hero)
            .child(aside)
            .children(state.unregistered.then(|| {
                note("Live activity is unavailable until the Embedded workspace is connected and authorized.").self_end()
            }))
    }
}

fn step(number: u8, heading: &'static str, description: &'static str) -> El {
    rune::row()
        .gap(8.0)
        .items_start()
        .child(
            rune::row()
                .size(22.0, 22.0)
                .radius(11.0)
                .fill(hex("#1B3B43"))
                .center()
                .child(note(number.to_string()).color(shell::mint()).a11y_hidden()),
        )
        .child(
            super::stack()
                .gap(2.0)
                .w(0.0)
                .grow(1.0)
                .child(super::label(heading, TEXT_PRIMARY))
                .child(note(description)),
        )
}
