//! The Studio reads retained decisions. Only the separately labelled recheck
//! requests a new result, which never replaces the recorded one.
mod discovery;
mod home;
mod intelligence;
pub(super) mod products;
pub(super) mod traffic;

use chrono::DateTime;
use fleetworks_contracts::watch::sources::SourceKind;
use fleetworks_contracts::watch::{Kind, WindowReply, WindowRequest};
use fleetworks_launch::Action;
use fleetworks_ui::chart::{proportional_bar, Segment};
use fleetworks_ui::shell::{self, Glyph};
use fleetworks_ui::theme::*;
use rune::{Cx, El, ScrollSpec, TextStyle, Tx};

use super::{Confirm, ReturnPoint, Screen, WatchState};

const PAGE: usize = 12;
const WORKSPACE_WIDTH: f32 = 1046.0;
const MINT: &str = "#63EDDB";
const CARD_EDGE: &str = "#2A3B4C";

fn stamp(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .map(|t| t.format("%d %b %Y  %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| "Time unavailable".into())
}
fn stack() -> El {
    rune::col().w_full().min_w(0.0).gap(10.0)
}
fn row() -> El {
    rune::row().w_full().center_y().flex_wrap().gap(8.0)
}
fn panel() -> El {
    stack()
        .padding(19.0)
        .fill(hex("#121D29"))
        .radius(12.0)
        .border(1.0, hex(CARD_EDGE))
}
fn label(value: impl Into<String>, color: &str) -> El {
    rune::text(value.into())
        .color(hex(color))
        .font(TextStyle::new(14.0, 500.0))
        .wrap_anywhere()
}
fn title(value: impl Into<String>) -> El {
    label(value, TEXT_PRIMARY).font(TextStyle::new(20.0, 610.0))
}
fn note(value: impl Into<String>) -> El {
    label(value, TEXT_SECONDARY).font(TextStyle::new(13.0, 400.0))
}
fn button(key: &str, text: &str, action: impl Fn(&mut WatchState, &mut Tx) + 'static) -> El {
    fleetworks_ui::button(key, text, &kit(), action)
}
fn request(consent: Confirm) -> impl Fn(&mut WatchState, &mut Tx) {
    move |state, tx| {
        if matches!(consent, Confirm::Scope) && state.can_edit_sources() {
            state.review_sources("watch-start", tx);
            return;
        }
        state.confirmation = Some(consent.clone());
        tx.focus("watch-cancel", tx.focus_visible());
        tx.scroll_to_y("watch-scroll", 0.0);
    }
}
fn badge(text: impl Into<String>, ink: &str, fill: &str) -> El {
    rune::row()
        .center_y()
        .px(10.0)
        .py(4.0)
        .radius(6.0)
        .fill(hex(fill))
        .child(label(text, ink).font(TextStyle::new(12.0, 650.0)))
}

fn icon_tile(glyph: Glyph, ink: &str, fill: &str, size: f32) -> El {
    rune::row()
        .size(size, size)
        .radius(8.0)
        .center()
        .fill(hex(fill))
        .child(shell::glyph(glyph, size * 0.55, hex(ink)))
        .a11y_hidden()
}

fn scope_line(name: &str, details: &str, glyph: Glyph, wide: bool) -> El {
    let (ink, fill) = if matches!(glyph, Glyph::Network) {
        ("#9BC5FF", "#20394E")
    } else {
        (MINT, "#20404B")
    };
    row()
        .items_start()
        .min_h(if wide { 104.0 } else { 0.0 })
        .padding(if wide { 17.0 } else { 11.0 })
        .gap(12.0)
        .radius(10.0)
        .fill(hex("#172B36"))
        .border(1.0, hex("#263D49"))
        .child(icon_tile(glyph, ink, fill, 42.0))
        .child(
            stack()
                .w(0.0)
                .grow(1.0)
                .gap(4.0)
                .child(title(name))
                .child(note(details)),
        )
        .child(badge("Selected scope", MINT, "#22424C"))
}

fn confirmation(state: &WatchState, consent: &Confirm, wide: bool) -> El {
    let mut body = panel()
        .padding(if wide { 26.0 } else { 15.0 })
        .gap(14.0)
        .child(kicker("PERMISSION REVIEW", MINT))
        .child(
            headline("Review access").font(TextStyle::new(if wide { 35.0 } else { 27.0 }, 730.0)),
        );
    match consent {
        Confirm::Scope => {
            body = body
                .child(note("Monitoring will start when you confirm the selected scope."))
                .children(state.files.then(|| scope_line("Files", "File revisions inside the registered Embedded folder. Vigil reads eligible file contents for hashes and bounded host extraction.", Glyph::Files, wide).key("watch-scope-files")))
                .children(state.network.then(|| scope_line("Network", if cfg!(target_os = "macos") {
                    "Interface counters and registered job send attempts. No packet bodies. Socket visibility is unavailable on macOS."
                } else {
                    "Interface counters, available sockets and registered job send attempts. No packet bodies."
                }, Glyph::Network, wide).key("watch-scope-network")))
                .child(note("Samples every five seconds until you stop, close Vigil or lose authorization."))
                .child(note("Retained observations remain available to this workspace. Adjust scope in Venture."));
        }
        Confirm::Sources { .. } => {
            if let Some(catalog) = state
                .reply
                .as_ref()
                .and_then(|reply| reply.snapshot.source_catalog.as_ref())
            {
                body = body.child(intelligence::source_choices(state, catalog));
            }
        }
        Confirm::Refresh => {
            body = body.child(note(
                "Contact Spamhaus for the public IP lists once. This sends no observed addresses.",
            ));
        }
        Confirm::Lookup { id, sha256 } => {
            body = body.child(note(format!("Share only the following SHA-256 digest from record #{id} with CIRCL hashlookup once. A file digest may identify a private file.")))
                .child(note(sha256));
        }
    }
    let actions = row()
        .pt(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], hex("#263947"))
        .child(home::secondary(
            "watch-cancel",
            "Cancel",
            Glyph::Close,
            WatchState::back,
        ))
        .child(rune::el().grow(1.0))
        .children((state.can_confirm() && !state.pending).then(|| {
            home::primary(
                "watch-confirm",
                match consent {
                    Confirm::Scope => "Confirm scope and start",
                    Confirm::Sources { .. }
                        if state.reply.as_ref().is_some_and(|reply| reply.owned) =>
                    {
                        "Confirm source changes"
                    }
                    Confirm::Sources { .. } => "Confirm sources and start",
                    _ => "Allow once",
                },
                Glyph::ArrowUpRight,
                WatchState::confirm,
            )
        }));
    body.child(actions)
}

fn destination(
    state: &WatchState,
    key: &str,
    name: &str,
    glyph: Glyph,
    screen: Screen,
    compact: bool,
) -> El {
    let active = if matches!(
        state.screen,
        Screen::Investigate | Screen::Graph | Screen::Replay
    ) {
        state
            .back
            .first()
            .map_or(Screen::Patterns, |point| point.screen)
    } else {
        state.screen
    } == screen;
    let select = move |s: &mut WatchState, tx: &mut Tx| {
        if s.screen != screen {
            s.back.clear();
            s.open(screen, None, tx);
        }
    };
    if compact {
        return shell::icon_button(key, name, glyph, active, shell::mint(), &kit(), select);
    }
    let body = rune::row()
        .h(42.0)
        .px(19.0)
        .center()
        .radius(9.0)
        .fill(if active {
            hex("#17383F")
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(hex("#1A3038"))
        .child(label(name, if active { "#63EDDB" } else { TEXT_SECONDARY }));
    home::action(body, key, name, select).description(if active { "Selected" } else { "Open view" })
}

fn monitoring_status(reply: &WindowReply) -> El {
    let (caption, background, ink) = if reply.snapshot.enabled {
        ("Monitoring active", "#112F35", "#63EDDB")
    } else {
        ("Monitoring off", "#1A242D", TEXT_SECONDARY)
    };
    rune::row()
        .key("watch-monitoring-status")
        .h(28.0)
        .px(14.0)
        .center()
        .radius(7.0)
        .fill(hex(background))
        .child(label(caption, ink).font(TextStyle::new(13.0, 650.0)))
}

fn instrument_tabs(state: &WatchState, compact: bool) -> El {
    row().key("watch-instruments").children(
        [
            (
                "watch-current-view",
                "Current",
                Glyph::Vigil,
                Screen::Current,
            ),
            ("watch-files", "Files", Glyph::Files, Screen::Files),
            ("watch-network", "Network", Glyph::Network, Screen::Network),
            (
                "watch-studio",
                "Vigil Studio",
                Glyph::Studio,
                Screen::Patterns,
            ),
            ("watch-tools", "Tools", Glyph::Tools, Screen::Tools),
        ]
        .map(|(key, caption, glyph, screen)| {
            destination(state, key, caption, glyph, screen, compact)
        }),
    )
}

fn platform_coverage() -> Option<El> {
    cfg!(target_os = "macos").then(|| {
        row()
            .key("watch-platform-coverage")
            .px(10.0)
            .py(7.0)
            .radius(8.0)
            .fill(hex("#362E23"))
            .child(label(
                "Partial coverage on macOS · Socket visibility unavailable",
                STATUS_WARN,
            ))
    })
}

// Anchor buckets to the latest retained observation, even when collection is stopped.
fn activity_strip(reply: &WindowReply) -> El {
    let records = &reply.snapshot.observations;
    let Some(last) = records.iter().map(|r| r.at_ms).max() else {
        return note("No retained activity");
    };
    let mut counts = [0_u32; 12];
    let mut warnings = [false; 12];
    for record in records {
        let age = (last - record.at_ms) / 300_000;
        if age < 12 {
            let slot = 11 - age as usize;
            counts[slot] += 1;
            warnings[slot] |= record.warning.is_some() && !record.reviewed;
        }
    }
    let peak = counts.iter().copied().max().unwrap_or(1).max(1);
    let total: u32 = counts.iter().sum();
    let mut bars = rune::row().gap(3.0).h(32.0).center_y();
    for (count, warning) in counts.into_iter().zip(warnings) {
        let color = if warning {
            hex(STATUS_WARN)
        } else {
            shell::mint()
        };
        let height = 2.0 + 28.0 * count as f32 / peak as f32;
        let bar = rune::el().w(6.0).h(height).radius(2.0).fill(color);
        bars = bars.child(bar.opacity(if count == 0 { 0.2 } else { 1.0 }));
    }
    let caption = format!("{} · 1 h", count_label(total as usize, "record"));
    let help = format!(
        "Five-minute intervals ending {}. Gold indicates pending warnings.",
        stamp(last)
    );
    rune::row()
        .key("watch-activity-strip")
        .gap(12.0)
        .center_y()
        .help(help.clone())
        .description(help)
        .child(bars.a11y_hidden())
        .child(note(caption))
}

fn count_label(count: usize, singular: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {singular}{suffix}")
}

pub(super) fn view(state: &WatchState, cx: &mut Cx<WatchState>) -> El {
    let [width, height] = cx.layout_size("vigil-shell").unwrap_or([640.0, 480.0]);
    let compact = width < 810.0;
    let header_height = if compact { 60.0 } else { 76.0 };
    let pad = if compact { 16.0 } else { 22.0 };
    let size = [
        (width - 2.0 * pad).clamp(0.0, WORKSPACE_WIDTH),
        height - header_height - 2.0 * pad,
    ];
    let compact_tabs = size[0] < 720.0;
    let k = kit();
    let line = hex("#233037");
    let header = rune::row()
        .key("watch-header")
        .w_full()
        .h(header_height)
        .center_y()
        .px(pad)
        .pl(pad + cx.titlebar_inset())
        .child(rune::el().grow(1.0).h_full().window_drag())
        .children(state.confirmation.is_none().then(|| {
            shell::settings_control::<WatchState>("watch-settings", false, &k, |s, _| {
                s.venture(Action::Settings);
            })
        }));
    let mut body = stack()
        .key("watch-workspace")
        .w(size[0] + 2.0 * pad)
        .self_center()
        .padding(pad)
        .gap(14.0);
    if let Some(message) = &state.message {
        body = body.child(note(message));
    }
    if let Some(consent) = &state.confirmation {
        if !compact_tabs && matches!(consent, Confirm::Scope) {
            body = body
                .child(
                    instrument_tabs(state, false)
                        .pb(8.0)
                        .border_sides([0.0, 0.0, 1.0, 0.0], line)
                        .child(rune::el().grow(1.0))
                        .children(
                            state
                                .reply
                                .as_ref()
                                .filter(|_| !state.stale())
                                .map(monitoring_status),
                        )
                        .inert()
                        .a11y_hidden(),
                )
                .children(platform_coverage());
        }
        body = body.child(confirmation(state, consent, !compact_tabs));
    } else {
        if let Some(reply) = state.reply.as_ref().filter(|_| !state.stale()) {
            let mut instruments = instrument_tabs(state, compact_tabs);
            if state.screen != Screen::Current && compact_tabs {
                instruments = instruments.children(home::monitoring(state, reply, true));
                if state.screen == Screen::Patterns && size[0] >= 580.0 {
                    let status = note(&reply.snapshot.status).w(0.0).grow(1.0);
                    instruments = instruments.child(status);
                } else {
                    body = body.child(note(&reply.snapshot.status));
                }
            } else if compact_tabs {
                instruments = instruments
                    .child(rune::el().grow(1.0))
                    .child(activity_strip(reply));
            } else {
                instruments = instruments
                    .pb(8.0)
                    .border_sides([0.0, 0.0, 1.0, 0.0], line)
                    .child(rune::el().grow(1.0))
                    .child(monitoring_status(reply));
                if state.screen != Screen::Current && reply.owned {
                    instruments = instruments.children(home::monitoring(state, reply, true));
                }
            }
            body = body.child(instruments);
            if !reply.maintenance {
                body = body.child(note(
                    "Read access only. Maintenance permission is required to start or review.",
                ));
            }
            if !state.retain_history {
                body=body.child(note("Observation is disabled. Allow retained observations in Venture settings to start Vigil."));
            } else if !state.files && !state.network {
                body = body.child(note(
                    "No monitoring scope selected. Choose files or network in Venture settings.",
                ));
            }
            if reply.snapshot.source_catalog.is_none() {
                body = body.children(platform_coverage());
            }
            body = body.child(match state.screen {
                Screen::Tools => tools(state, reply, size[0])
                    .children(intelligence::coverage(state, reply, true))
                    .children(stopped_note(reply)),
                Screen::Investigate | Screen::Graph | Screen::Replay => {
                    detail(state, reply, size[0]).children(stopped_note(reply))
                }
                _ => history(state, reply, size),
            });
        } else {
            if !compact_tabs && state.unregistered {
                body = body.child(
                    instrument_tabs(state, false)
                        .pb(8.0)
                        .border_sides([0.0, 0.0, 1.0, 0.0], line)
                        .child(rune::el().grow(1.0))
                        .child(badge("Offline", STATUS_WARN, "#302A26"))
                        .inert()
                        .a11y_hidden(),
                );
            }
            body = body.child(home::disconnected(state, size));
        }
    }
    let scroll = stack()
        .key("watch-scroll")
        .min_h(0.0)
        .grow(1.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_anchor()
        .child(body);
    rune::col()
        .key("vigil-shell")
        .w_full()
        .h_full()
        .radial_gradient(
            [0.8, 0.14],
            [width * 0.64, height * 0.83],
            [(0.0, hex("#10242A")), (1.0, hex("#090E17"))],
        )
        .children((!compact).then(|| {
            let art_width = (width * 0.86).min(1300.0);
            shell::hero(Glyph::Vigil, art_width, 460.0)
                .absolute(width - art_width, 0.0)
                .opacity(0.12)
                .inert()
                .a11y_hidden()
        }))
        .child(header)
        .child(scroll)
}

fn tools(state: &WatchState, reply: &WindowReply, width: f32) -> El {
    let compact = width < 720.0;
    let summary_card = || {
        let card = panel();
        if compact {
            card.padding(11.0).gap(6.0)
        } else {
            card
        }
    };
    let snapshot = &reply.snapshot;
    let model = snapshot.model.trim();
    let policy_status = (!model.is_empty()).then_some(model).or_else(|| {
        snapshot
            .policy_inventory
            .is_none()
            .then_some("Policy status unavailable")
    });
    let policy_inventory = snapshot.policy_inventory.as_ref().map(|policy| {
        note(match &policy.loaded_sha256 {
            Some(hash) => format!("Loaded policy SHA-256 · {hash}"),
            None => "Policy unavailable · local mandatory rules only".into(),
        })
    });
    let policy = summary_card()
        .min_h(if compact { 0.0 } else { 220.0 })
        .child(kicker("LOCAL POLICY", "#63EDDB"))
        .child(title("Independent local rules"))
        .child(note("Mandatory local rules continue when the local selector waits. A send attempt does not establish that a transfer succeeded."))
        .children(policy_status.map(|status| note(status).key("watch-tools-policy-status")
            .pt(if compact { 5.0 } else { 9.0 }).border_sides([1.0, 0.0, 0.0, 0.0], hex(CARD_EDGE))))
        .children(policy_inventory);
    let feed = snapshot.feed.trim();
    let provider_status = if feed.is_empty() {
        "Provider coverage unavailable".to_owned()
    } else {
        format!("Provider coverage · {feed}")
    };
    let provider = summary_card()
        .child(kicker("PROVIDER COVERAGE", TEXT_SECONDARY))
        .child(
            label(
                provider_status,
                if feed.is_empty() {
                    STATUS_WARN
                } else {
                    TEXT_PRIMARY
                },
            )
            .key("watch-tools-provider-status")
            .font(TextStyle::new(if compact { 20.0 } else { 25.0 }, 700.0)),
        )
        .child(note("Internet actions require permission."))
        .child(
            home::secondary(
                "watch-provider-settings",
                "Review provider access",
                Glyph::ArrowUpRight,
                |s, _| s.venture(Action::Settings),
            )
            .self_start(),
        );
    let authorized = state.providers && reply.maintenance;
    let checks = panel()
        .child(title("Additional checks"))
        .child(row().py(7.0)
            .child(icon_tile(Glyph::Network, "#83ACFF", "#23374C", 44.0))
            .child(stack().w(0.0).grow(1.0).gap(4.0)
                .child(label("Public IP lists", TEXT_PRIMARY))
                .child(note("A refresh sends no observed addresses and requires one-time consent.")))
            .child(if authorized {
                button("watch-refresh", "Refresh IP lists…", request(Confirm::Refresh))
            } else {
                badge("Permission required", STATUS_WARN, "#3A3129")
            }))
        .child(row().py(11.0).border_sides([1.0, 0.0, 0.0, 0.0], hex(CARD_EDGE))
            .child(icon_tile(Glyph::Files, MINT, "#20404B", 44.0))
            .child(stack().w(0.0).grow(1.0).gap(4.0)
                .child(label("File digest lookup", TEXT_PRIMARY))
                .child(note("Only the selected digest is shared after consent. A digest may identify a private file.")))
            .child(badge("Per-record consent", TEXT_SECONDARY, "#233040")))
        .child(note("Online checks run only after the applicable confirmation."));
    let heading = headline("Tools and policies");
    let subtitle = note("Local checks and approved provider access");
    if compact {
        stack()
            .gap(10.0)
            .child(stack().gap(3.0).child(heading).child(subtitle))
            .child(stack().gap(8.0).child(policy).child(provider))
            .child(checks)
    } else {
        stack()
            .gap(14.0)
            .child(heading)
            .child(subtitle)
            .child(split(width, policy, provider, 0.60))
            .child(checks)
    }
}

fn split(width: f32, left: El, right: El, share: f32) -> El {
    if width < 720.0 {
        stack().gap(14.0).child(left).child(right)
    } else {
        rune::row()
            .w_full()
            .min_w(0.0)
            .gap(14.0)
            .child(left.w(0.0).grow(share))
            .child(right.w(0.0).grow(1.0 - share))
    }
}

fn kicker(text: &str, color: &str) -> El {
    label(text, color).font(TextStyle {
        tracking: 1.4,
        ..TextStyle::new(11.0, 700.0)
    })
}

fn headline(text: impl Into<String>) -> El {
    title(text)
        .font(TextStyle::new(27.0, 700.0))
        .role("heading")
}

fn metric(count: usize, text: &str, color: &str) -> El {
    rune::row()
        .center_y()
        .gap(6.0)
        .child(label(count.to_string(), color).font(TextStyle::new(29.0, 700.0)))
        .child(note(text))
}

fn observation_link(key: &str, caption: &str, id: u64) -> El {
    let opener = key.to_owned();
    button(key, caption, move |s, tx| {
        s.investigate(id, opener.clone(), tx)
    })
}

fn activity_by_source(rows: &[&fleetworks_contracts::watch::Observation]) -> El {
    let files = rows
        .iter()
        .filter(|r| matches!(r.kind, Kind::File | Kind::Removed | Kind::Lookup))
        .count();
    let network = rows
        .iter()
        .filter(|r| matches!(r.kind, Kind::Interface | Kind::Socket | Kind::Request))
        .count();
    let sources = [
        Segment::<WatchState> {
            key: "files",
            label: "file records",
            count: files as u64,
            color: shell::mint(),
            activate: Some(|s, tx| s.open(Screen::Files, None, tx)),
        },
        Segment {
            key: "network",
            label: "network records",
            count: network as u64,
            color: hex("#83ACFF"),
            activate: Some(|s, tx| s.open(Screen::Network, None, tx)),
        },
    ];
    panel()
        .child(kicker("OBSERVATIONS BY SOURCE", TEXT_SECONDARY))
        .child(
            proportional_bar("watch-sources", "Sources", &sources, &kit())
                .h(16.0)
                .clip_rounded(6.0),
        )
        .child(
            row().children(
                [
                    (
                        "watch-file-count",
                        "Files",
                        files,
                        Screen::Files,
                        Glyph::Files,
                        MINT,
                    ),
                    (
                        "watch-net-count",
                        "Network",
                        network,
                        Screen::Network,
                        Glyph::Network,
                        "#9BC5FF",
                    ),
                ]
                .map(|(key, caption, count, screen, glyph, ink)| {
                    home::action(
                        rune::row()
                            .w(0.0)
                            .grow(1.0)
                            .center_y()
                            .gap(8.0)
                            .radius(8.0)
                            .hover(hex("#213342"))
                            .child(icon_tile(glyph, ink, "#213848", 38.0))
                            .child(
                                stack()
                                    .w(0.0)
                                    .grow(1.0)
                                    .gap(2.0)
                                    .child(label(caption, TEXT_PRIMARY))
                                    .child(note(count.to_string())),
                            ),
                        key,
                        &format!("{caption} · {count}"),
                        move |s, tx| s.open(screen, None, tx),
                    )
                }),
            ),
        )
}

fn file_activity(
    rows: &[&fleetworks_contracts::watch::Observation],
    warnings: usize,
    width: f32,
) -> El {
    let revisions = rows.iter().filter(|r| r.kind == Kind::File).count();
    let classifications = [
        Segment::<WatchState> {
            key: "recorded",
            label: "file records without unreviewed warnings",
            count: rows.len().saturating_sub(warnings) as u64,
            color: shell::mint(),
            activate: None,
        },
        Segment {
            key: "review",
            label: "file records needing review",
            count: warnings as u64,
            color: hex(STATUS_WARN),
            activate: None,
        },
    ];
    let file_records: Vec<_> = rows
        .iter()
        .copied()
        .filter(|r| r.kind == Kind::File)
        .collect();
    let mut timeline = panel()
        .child(kicker("RETAINED FILE ACTIVITY", TEXT_SECONDARY))
        .child(headline(count_label(revisions, "revision")));
    if let Some(last) = file_records.iter().map(|r| r.at_ms).max() {
        let mut bars = [0_u32; 12];
        for record in file_records {
            let age = (last - record.at_ms) / 300_000;
            if age < 12 {
                bars[11 - age as usize] += 1;
            }
        }
        let peak = bars.iter().copied().max().unwrap_or_default().max(1);
        timeline = timeline
            .child(note("Latest retained hour · five-minute intervals"))
            .child(
                rune::row()
                    .key("watch-file-timeline")
                    .w_full()
                    .h(66.0)
                    .gap(5.0)
                    .items_end()
                    .description(
                        bars.iter()
                            .map(u32::to_string)
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .children(bars.map(|count| {
                        let height = if count == 0 {
                            2.0
                        } else {
                            64.0 * count as f32 / peak as f32
                        };
                        rune::el()
                            .w(0.0)
                            .grow(1.0)
                            .h(height)
                            .radius(2.0)
                            .fill(if count == 0 {
                                hex("#3C515F")
                            } else {
                                shell::mint()
                            })
                    })),
            )
            .child(
                row()
                    .child(note(stamp(last.saturating_sub(3_600_000))))
                    .child(rune::el().grow(1.0))
                    .child(note(stamp(last))),
            );
    } else {
        timeline = timeline.child(note("No retained file revisions in this view."));
    }
    let classification = panel()
        .child(kicker("RECORD CLASSIFICATION", TEXT_SECONDARY))
        .child(headline(count_label(rows.len(), "file record")))
        .child(note(if warnings == 0 {
            "No file warnings in this filtered view."
        } else {
            "Unreviewed file warnings in this view."
        }))
        .child(
            proportional_bar(
                "watch-file-types",
                "File records by review state",
                &classifications,
                &kit(),
            )
            .h(16.0),
        )
        .child(metric(
            rows.len().saturating_sub(warnings),
            "recorded",
            TEXT_PRIMARY,
        ))
        .child(metric(warnings, "need review", STATUS_WARN));
    split(width, timeline, classification, 0.62)
}

fn history(state: &WatchState, reply: &WindowReply, size: [f32; 2]) -> El {
    let snapshot = &reply.snapshot;
    let instrument_width = if snapshot.intelligence.is_some() && size[0] < 1000.0 {
        size[0].min(719.0)
    } else {
        size[0]
    };
    let rows: Vec<_> = snapshot
        .observations
        .iter()
        .rev()
        .filter(|record| {
            let matches = match state.screen {
                Screen::Files if record.kind == Kind::Gap => !matches!(
                    record.source,
                    Some(
                        SourceKind::Interfaces
                            | SourceKind::TcpSockets
                            | SourceKind::RegisteredRequests
                    )
                ),
                Screen::Files => matches!(record.kind, Kind::File | Kind::Removed | Kind::Lookup),
                Screen::Network if record.kind == Kind::Gap => !matches!(
                    record.source,
                    Some(SourceKind::FileMetadata | SourceKind::FileHashes | SourceKind::FileHosts)
                ),
                Screen::Network => {
                    matches!(record.kind, Kind::Socket | Kind::Interface | Kind::Request)
                }
                _ => true,
            };
            matches && (!state.warnings_only || record.warning.is_some())
        })
        .collect();
    let warnings = rows
        .iter()
        .filter(|r| r.warning.is_some() && !r.reviewed)
        .count();
    let gaps = rows.iter().filter(|r| r.kind == Kind::Gap).count();
    let page = state.page.min(rows.len().saturating_sub(1) / PAGE);
    let show_cover = state.screen == Screen::Current;
    let shown = if show_cover && page == 0 {
        home::RECENT
    } else {
        0
    };
    let (heading, description) = match state.screen {
        Screen::Patterns => ("Vigil Studio", "Patterns and retained decisions"),
        Screen::Files => ("File revisions", "Scoped files and recorded local checks"),
        Screen::Network => (
            "Network activity",
            "Interface counters, available sockets and registered send attempts",
        ),
        _ => ("Current activity", "Retained observations"),
    };
    let controls = row()
        .children((!state.pending).then(|| {
            button("watch-refresh-status", "Refresh status", |s, _| {
                s.send(WindowRequest::Status);
            })
        }))
        .child(button(
            "watch-filter",
            if state.warnings_only {
                "Show all"
            } else {
                "Warnings only"
            },
            |s, _| {
                s.warnings_only = !s.warnings_only;
                s.studio.clear_selection();
                s.page = 0;
            },
        ));
    let segments = [
        Segment::<WatchState> {
            key: "warnings",
            label: "unreviewed warnings",
            count: warnings as u64,
            color: hex(STATUS_WARN),
            activate: None,
        },
        Segment {
            key: "other",
            label: "other records",
            count: rows.len().saturating_sub(warnings) as u64,
            color: shell::mint(),
            activate: None,
        },
    ];
    let mut list = stack().gap(14.0);
    if show_cover {
        let overview = panel()
            .child(kicker("CURRENT ACTIVITY · RETAINED", TEXT_SECONDARY))
            .child(
                row()
                    .child(metric(rows.len(), "records", TEXT_PRIMARY))
                    .child(rune::el().grow(1.0))
                    .child(metric(warnings, "need review", STATUS_WARN))
                    .child(rune::el().grow(1.0))
                    .child(metric(gaps, "recorded gaps", TEXT_SECONDARY)),
            )
            .child(proportional_bar(
                "watch-counts",
                "Visible records",
                &segments,
                &kit(),
            ))
            .child(note(
                "Warnings are findings to review. They do not establish malware.",
            ))
            .child(controls);
        let overview = stack()
            .children(intelligence::coverage(state, reply, false))
            .child(split(size[0], overview, activity_by_source(&rows), 0.60));
        list = list.child(home::connected(
            state,
            reply,
            &rows,
            [size[0], size[1] - 60.0],
            overview,
        ));
    } else {
        if state.screen == Screen::Patterns && (580.0..720.0).contains(&size[0]) {
            list = list.gap(8.0).child(
                row()
                    .child(title(heading))
                    .child(controls.w(0.0).grow(1.0).justify_end()),
            );
        } else {
            list = list.child(
                row()
                    .child(
                        stack()
                            .w(0.0)
                            .grow(1.0)
                            .gap(2.0)
                            .child(headline(heading))
                            .child(note(description)),
                    )
                    .child(controls.w(0.0).grow(0.52).justify_end()),
            );
        }
        if state.screen == Screen::Files {
            list = list
                .children(intelligence::behavior(
                    snapshot,
                    intelligence::Domain::Files,
                ))
                .child(file_activity(&rows, warnings, instrument_width));
        } else if state.screen == Screen::Patterns {
            list = list.child(products::view(state, reply, &rows, size[0]));
        } else if state.screen == Screen::Network && !state.warnings_only {
            list = list
                .children(intelligence::behavior(
                    snapshot,
                    intelligence::Domain::Network,
                ))
                .child(traffic::view(&state.traffic, snapshot, instrument_width));
        } else {
            list = list.child(
                panel()
                    .child(proportional_bar(
                        "watch-counts",
                        "Visible records",
                        &segments,
                        &kit(),
                    ))
                    .child(note(format!(
                        "{} · {} · {}",
                        count_label(rows.len(), "record"),
                        count_label(warnings, "unreviewed warning"),
                        count_label(gaps, "coverage gap")
                    ))),
            );
        }
        if state.screen == Screen::Patterns {
            list = list.children(
                snapshot
                    .intelligence
                    .as_ref()
                    .map(|frame| intelligence::correlation(frame, size[0])),
            );
        }
    }
    if rows.is_empty() {
        return list.child(note("No matching observations retained in this view."));
    }
    let heads = rows.iter().skip(page * PAGE + shown).take(PAGE - shown);
    let mut records = panel().child(
        row()
            .child(title("Retained observations"))
            .child(rune::el().grow(1.0))
            .child(note(format!(
                "{}–{} of {}",
                page * PAGE + shown + 1,
                ((page + 1) * PAGE).min(rows.len()),
                rows.len()
            ))),
    );
    for record in heads {
        let id = record.id;
        let key = format!("watch-observation-{id}");
        let opener = observation_link(&key, &format!("Investigate #{id}"), id);
        let mut entry = stack()
            .gap(4.0)
            .py(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], hex("#263947"))
            .child(
                row()
                    .child(if state.screen == Screen::Files {
                        icon_tile(Glyph::Files, MINT, "#20404B", 42.0)
                    } else {
                        icon_tile(Glyph::Network, "#9BC5FF", "#23374C", 42.0)
                    })
                    .child(
                        stack()
                            .w(0.0)
                            .grow(1.0)
                            .gap(2.0)
                            .child(kicker(
                                &format!("#{id} · {:?}", record.kind),
                                TEXT_SECONDARY,
                            ))
                            .child(title(&record.subject))
                            .child(note(stamp(record.at_ms))),
                    )
                    .child(opener),
            );
        if let Some(warning) = &record.warning {
            let status = if record.reviewed {
                "Reviewed"
            } else {
                "Needs review"
            };
            entry = entry.child(label(format!("{status} · {warning}"), STATUS_WARN));
        } else {
            entry = entry.child(note(&record.detail));
        }
        if record.kind == Kind::Request {
            entry = entry.child(note("Registered send attempt · Transfer outcome unknown"));
        }
        if state.screen == Screen::Files {
            if let Some(related) = snapshot.observations.iter().rev().find(|r| {
                r.decision
                    .as_ref()
                    .is_some_and(|decision| decision.related.contains(&id))
            }) {
                let caption = format!("Open related observation #{}", related.id);
                entry = entry.child(
                    row()
                        .px(8.0)
                        .py(4.0)
                        .radius(6.0)
                        .fill(hex("#152A34"))
                        .child(note(format!(
                            "Related retained evidence in {}",
                            related.subject
                        )))
                        .child(rune::el().grow(1.0))
                        .child(observation_link(
                            &format!("watch-related-{}", related.id),
                            &caption,
                            related.id,
                        )),
                );
            }
        }
        records = records.child(entry);
    }
    if rows.len().saturating_sub(page * PAGE) > shown {
        list = list.child(records);
    }
    if rows.len() > PAGE {
        let mut pages = row().child(note(format!(
            "Page {} of {}",
            page + 1,
            rows.len().div_ceil(PAGE)
        )));
        if page > 0 {
            pages = pages.child(button("watch-newer", "Newer", move |s, tx| {
                s.page = page - 1;
                tx.scroll_to_y("watch-scroll", 0.0);
            }));
        }
        if (page + 1) * PAGE < rows.len() {
            pages = pages.child(button("watch-older", "Older", move |s, tx| {
                s.page = page + 1;
                tx.scroll_to_y("watch-scroll", 0.0);
            }));
        }
        list = list.child(pages);
    }
    list.children(stopped_note(reply))
}

fn stopped_note(reply: &WindowReply) -> Option<El> {
    (!reply.snapshot.enabled)
        .then(|| note("Retained observations remain available while monitoring is off.").self_end())
}

fn switch_detail(
    id: u64,
    from: Screen,
    target: Screen,
    key: &'static str,
) -> impl Fn(&mut WatchState, &mut Tx) {
    move |state, tx| {
        state.back.push(ReturnPoint {
            id,
            screen: from,
            opener: key.into(),
            page: 0,
        });
        state.open(target, Some(id), tx);
        tx.focus("watch-back", tx.focus_visible());
    }
}

fn observation_node(
    record: Option<&fleetworks_contracts::watch::Observation>,
    id: u64,
    selected: bool,
) -> El {
    let tone = if selected { STATUS_WARN } else { "#63EDDB" };
    let caption = if selected {
        "SELECTED FINDING"
    } else {
        "EARLIER EVIDENCE"
    };
    let body = panel()
        .border(1.0, hex(tone))
        .fill(hex("#132733"))
        .child(kicker(&format!("{caption} · #{id}"), tone));
    if let Some(record) = record {
        body.child(headline(&record.subject))
            .child(note(&record.detail))
            .child(note(stamp(record.at_ms)))
    } else {
        body.child(title("Observation unavailable"))
            .child(note("Try opening the retained record."))
    }
}

fn detail(state: &WatchState, reply: &WindowReply, width: f32) -> El {
    let wide = width >= 720.0;
    let back = if matches!(state.screen, Screen::Graph | Screen::Replay) {
        "Back to finding"
    } else {
        "Back to observations"
    };
    let body = stack().gap(14.0).child(row().child(home::secondary(
        "watch-back",
        back,
        Glyph::Back,
        WatchState::back,
    )));
    let Some(record) = state.selected.and_then(|id| state.record(id)) else {
        return body.child(label(
            if state.pending {
                "Reading the selected record…"
            } else {
                "This retained record expired or is unavailable."
            },
            STATUS_WARN,
        ));
    };
    let id = record.id;
    if state.screen == Screen::Investigate {
        let mut source = panel()
            .min_h(if wide { 170.0 } else { 0.0 })
            .child(
                row()
                    .child(
                        stack()
                            .w(0.0)
                            .grow(1.0)
                            .gap(4.0)
                            .child(kicker(&format!("OBSERVATION #{id}"), "#63EDDB"))
                            .child(headline(&record.subject)),
                    )
                    .children(record.warning.as_ref().map(|_| {
                        if record.reviewed {
                            badge("Reviewed", TEXT_SECONDARY, "#243544")
                        } else {
                            badge("Needs review", STATUS_WARN, "#3A3129")
                        }
                    })),
            )
            .child(note(format!("{} · {:?}", stamp(record.at_ms), record.kind)))
            .child(label(&record.detail, TEXT_PRIMARY));
        if record.kind == Kind::Request {
            source = source.child(label(
                "Registered send attempt · Transfer outcome unknown",
                STATUS_WARN,
            ));
        } else if record.kind == Kind::Interface {
            source = source.child(note(format!(
                "Observed over {} ms · {} B sent · {} B received",
                record.duration_ms, record.sent, record.received
            )));
        }
        let mut finding = panel()
            .min_h(if wide { 185.0 } else { 0.0 })
            .child(kicker("FINDING", STATUS_WARN));
        if let Some(decision) = &record.decision {
            finding = finding
                .child(title(decision.selected.label()))
                .child(note(&decision.result));
        } else {
            finding = finding.child(note("No decision was recorded for this observation."));
        }
        if let Some(warning) = &record.warning {
            finding = finding.child(note(warning));
        }
        if record.kind == Kind::Request {
            finding = finding.child(badge(
                "This evidence does not establish a data transfer.",
                STATUS_WARN,
                "#3A3129",
            ));
        }
        let fields = [
            ("Host", &record.host),
            ("IP", &record.ip),
            ("App", &record.app),
            ("Job", &record.job_id),
            ("SHA-256", &record.sha256),
        ];
        let context = panel()
            .child(kicker("RECORDED CONTEXT", TEXT_SECONDARY))
            .children(fields.into_iter().filter_map(|(caption, value)| {
                value.as_ref().map(|value| {
                    stack()
                        .gap(3.0)
                        .pb(7.0)
                        .border_sides([0.0, 0.0, 1.0, 0.0], hex(CARD_EDGE))
                        .child(note(caption))
                        .child(label(value, TEXT_PRIMARY))
                })
            }));
        let details = if fields.iter().any(|(_, value)| value.is_some()) {
            split(width, finding, context, 0.63)
        } else {
            finding
        };
        let mut actions = row()
            .children(
                (record.decision.is_some() || record.intelligence.is_some()).then(|| {
                    home::primary(
                        "watch-graph",
                        "Evidence graph",
                        Glyph::Studio,
                        switch_detail(id, Screen::Investigate, Screen::Graph, "watch-graph"),
                    )
                }),
            )
            .children(
                (record.decision.is_some() || record.intelligence.is_some()).then(|| {
                    home::secondary(
                        "watch-replay",
                        "Replay",
                        Glyph::Play,
                        switch_detail(id, Screen::Investigate, Screen::Replay, "watch-replay"),
                    )
                }),
            )
            .child(home::secondary(
                "watch-view-studio",
                "View in Studio",
                Glyph::ArrowUpRight,
                |s, _| s.venture(Action::Studio),
            ))
            .child(rune::el().grow(1.0));
        if reply.maintenance && record.warning.is_some() {
            let reviewed = record.reviewed;
            actions = actions.child(home::secondary(
                "watch-review",
                if reviewed {
                    "Mark unreviewed"
                } else {
                    "Mark reviewed"
                },
                Glyph::ArrowUpRight,
                move |s, _| {
                    s.send(WindowRequest::Review {
                        id,
                        reviewed: !reviewed,
                    })
                },
            ));
        }
        if state.providers && reply.maintenance && record.kind == Kind::File {
            if let Some(hash) = &record.sha256 {
                actions = actions.child(button(
                    "watch-lookup",
                    "Check digest…",
                    request(Confirm::Lookup {
                        id,
                        sha256: hash.clone(),
                    }),
                ));
            }
        }
        return body
            .child(source)
            .child(details)
            .children(products::review(state, record))
            .child(actions)
            .children(
                record
                    .intelligence
                    .as_ref()
                    .map(|frame| intelligence::correlation(frame, width)),
            )
            .children((reply.maintenance && record.warning.is_some()).then(|| {
                note("Review changes whether the finding needs attention. The retained evidence is preserved.")
            }));
    }
    if state.screen == Screen::Graph || record.decision.is_none() {
        if let Some(frame) = &record.intelligence {
            let actions = row()
                .child(home::secondary(
                    "watch-view-studio",
                    "View in Studio",
                    Glyph::ArrowUpRight,
                    |s, _| s.venture(Action::Studio),
                ))
                .children((!state.pending).then(|| {
                    button(
                        "watch-correlation-check",
                        "Recheck evidence references",
                        move |s, _| {
                            s.send(WindowRequest::RecheckCorrelation { id });
                        },
                    )
                }));
            return body
                .child(intelligence::correlation(frame, width))
                .child(actions)
                .children(
                    state
                        .correlation_recheck
                        .as_ref()
                        .filter(|recheck| recheck.observation_id == id)
                        .map(intelligence::recheck),
                );
        }
    }
    let Some(decision) = &record.decision else {
        return body
            .child(headline(&record.subject))
            .child(note("No decision was recorded for this observation."));
    };
    if state.screen == Screen::Graph {
        let header = row()
            .child(
                stack()
                    .w(0.0)
                    .grow(1.0)
                    .gap(2.0)
                    .child(headline("Evidence graph"))
                    .child(note(format!(
                        "Recorded evidence links for #{id} · {}",
                        record.subject
                    ))),
            )
            .child(badge(
                count_label(decision.related.len(), "recorded relationship"),
                MINT,
                "#1A3642",
            ));
        let mut graph = panel()
            .gap(14.0)
            .child(kicker("EVIDENCE RELATIONSHIP", "#63EDDB"));
        if decision.related.is_empty() {
            return body
                .child(header)
                .child(graph.child(note("No earlier evidence was linked.")));
        }
        let mut links = stack().gap(8.0);
        let mut selected_node = Some(observation_node(Some(record), id, true));
        for &related in &decision.related {
            let key = format!("watch-link-{related}");
            let earlier = state.record(related);
            let relation = earlier
                .filter(|earlier| {
                    (record.host.as_ref().is_some_and(|value| !value.is_empty())
                        && earlier.host == record.host)
                        || (record.ip.as_ref().is_some_and(|value| !value.is_empty())
                            && earlier.ip == record.ip)
                })
                .map_or(decision.selected.label(), |_| "Shared destination");
            let earlier_node = observation_node(earlier, related, false)
                .child(observation_link(&key, &format!("Open #{related}"), related).self_start());
            if wide && decision.related.len() == 1 {
                let edge = stack()
                    .w_frac(0.22)
                    .self_center()
                    .items_center()
                    .gap(4.0)
                    .child(badge(relation, MINT, "#1A3642"))
                    .child(
                        row()
                            .gap(0.0)
                            .child(rune::el().h(2.0).grow(1.0).fill(hex(MINT)))
                            .child(label("›", MINT).a11y_hidden()),
                    );
                if let Some(selected) = selected_node.take() {
                    links = links.child(
                        rune::row()
                            .w_full()
                            .gap(0.0)
                            .child(earlier_node.w(0.0).grow(1.0).min_h(190.0))
                            .child(edge)
                            .child(selected.w(0.0).grow(1.0).min_h(190.0)),
                    );
                }
            } else {
                links = links.child(earlier_node).child(
                    row()
                        .child(label(relation, "#63EDDB"))
                        .child(label("→", "#63EDDB").a11y_hidden()),
                );
            }
        }
        let relationship = if let Some(selected) = selected_node {
            split(width, links, selected, 0.56)
        } else {
            links
        };
        graph = graph.child(relationship)
            .child(stack().padding(10.0).radius(7.0).fill(hex("#26343E"))
                .child(label("Evidence only", TEXT_PRIMARY))
                .child(note(if record.kind == Kind::Request {
                    "Shared attributes alone do not establish causation. Transfer outcome remains unknown."
                } else {
                    "Shared attributes alone do not establish causation."
                })));
        return body.child(header).child(graph).child(
            row()
                .child(observation_link(
                    "watch-graph-selected",
                    &format!("Open #{id}"),
                    id,
                ))
                .child(rune::el().grow(1.0))
                .child(home::primary(
                    "watch-graph-replay",
                    "Replay decision",
                    Glyph::Play,
                    switch_detail(id, Screen::Graph, Screen::Replay, "watch-graph-replay"),
                )),
        );
    }
    let earlier = reply
        .snapshot
        .observations
        .iter()
        .filter(|candidate| candidate.id < id && candidate.decision.is_some())
        .map(|candidate| candidate.id)
        .max();
    let later = reply
        .snapshot
        .observations
        .iter()
        .filter(|candidate| candidate.id > id && candidate.decision.is_some())
        .map(|candidate| candidate.id)
        .min();
    let mut steps = row();
    for (key, caption, target) in [
        ("watch-previous-decision", "Previous decision", earlier),
        ("watch-next-decision", "Next decision", later),
    ] {
        if let Some(target) = target {
            steps = steps.child(button(key, caption, move |s, tx| {
                s.open(Screen::Replay, Some(target), tx);
                tx.focus("watch-back", tx.focus_visible());
            }));
        }
    }
    let mut rank = panel()
        .min_h(if wide { 344.0 } else { 0.0 })
        .child(kicker("RANKED INPUTS", TEXT_SECONDARY))
        .children(
            decision
                .inference
                .is_none()
                .then(|| note("Recorded order · confidence scores unavailable")),
        );
    if decision.ranked.is_empty() {
        rank = rank.child(note("No ranked inputs were retained."));
    }
    for (index, action) in decision.ranked.iter().enumerate() {
        let selected = *action == decision.selected;
        rank = rank.child(
            row()
                .padding(12.0)
                .radius(8.0)
                .fill(hex(if selected { "#17383F" } else { "#172B36" }))
                .border(1.0, hex(if selected { "#3D7C7A" } else { CARD_EDGE }))
                .child(
                    rune::row()
                        .size(28.0, 28.0)
                        .radius(14.0)
                        .center()
                        .fill(hex(if selected { MINT } else { "#2B4253" }))
                        .child(label(
                            (index + 1).to_string(),
                            if selected { "#071E23" } else { TEXT_SECONDARY },
                        )),
                )
                .child(
                    stack()
                        .w(0.0)
                        .grow(1.0)
                        .gap(2.0)
                        .child(label(action.label(), TEXT_PRIMARY))
                        .child(note(if selected { "Selected" } else { "Alternative" })),
                ),
        );
    }
    let mut replay = panel()
        .child(kicker("RECORDED POLICY", "#63EDDB"))
        .child(title(if decision.model.is_empty() {
            "Policy identity unavailable"
        } else {
            &decision.model
        }))
        .child(kicker("RECORDED RESULT", TEXT_SECONDARY))
        .child(label(&decision.result, TEXT_PRIMARY))
        .child(note(format!("Decision · {}", decision.selected.label())));
    if let Some(trace) = &decision.inference {
        replay = replay.child(note(format!("Receipt v{} · {} · cutoff #{} · {:?}", trace.version, trace.feature_schema, trace.cutoff_id, trace.reason)))
            .child(note(format!("Eligible mask {:#x} · {} retained inputs · {} observed gaps · {} dropped by history limit · {} dropped by bucket limit", trace.eligible_mask, trace.coverage.retained, trace.coverage.observed_gaps, trace.coverage.dropped_by_history_limit, trace.coverage.dropped_by_bucket_limit)));
        use fleetworks_contracts::watch::{ActionProducer, PolicyActivation};
        replay = replay
            .child(note(match &trace.activation {
                Some(PolicyActivation::Bundled) => "Original activation · bundled checkpoint",
                Some(PolicyActivation::RejectedBundle { .. }) => {
                    "Original activation · rejected bundle"
                }
                None => "Original activation unavailable",
            }))
            .child(note(match trace.producer {
                Some(ActionProducer::GruV1) => "Choice by GRU v1",
                Some(ActionProducer::EligibilityV1) => "Choice by eligibility rule",
                Some(ActionProducer::ConfidenceGuardV1) => "Choice by confidence guard",
                Some(ActionProducer::UnavailableWaitV1) => "Model unavailable · wait rule",
                None if trace.feature_schema == "watch-distilled-relations-v2" => {
                    "Choice by distilled Vigil v2"
                }
                None if trace.feature_schema == "watch-distilled-counts-v1" => {
                    "Choice by distilled Vigil v1"
                }
                None => "Choice producer unavailable",
            }));
        if let Some(scores) = &trace.scores {
            replay = replay.child(note(format!(
                "Before fallback · {} · confidence {:.3} · threshold {:.3}",
                scores.top_action.label(),
                f64::from(scores.confidence_millionths) / 1_000_000.0,
                f64::from(scores.threshold_millionths) / 1_000_000.0
            )));
        }
        if let Some(hash) = &trace.checkpoint_sha256 {
            replay = replay.child(note(format!("Recorded checkpoint · {hash}")));
        }
    } else {
        replay = replay.child(label(
            "Legacy decision · no inference receipt retained.",
            STATUS_WARN,
        ));
    }
    if record.kind == Kind::Request {
        replay = replay.child(
            stack()
                .gap(4.0)
                .padding(12.0)
                .radius(8.0)
                .fill(hex("#26343E"))
                .child(label("Transfer outcome unknown.", TEXT_PRIMARY))
                .child(note("The retained record describes a send attempt.")),
        );
    }
    let action = decision.selected;
    if record.eligible().contains(&action) {
        replay = replay.child(row().child(home::secondary(
            "watch-check",
            "Recheck retained evidence",
            Glyph::ArrowUpRight,
            move |s, _| {
                s.send(WindowRequest::Check { id, action });
            },
        )));
    }
    let mut view = body.child(headline("Decision replay"))
        .child(note(format!("#{id} {} · Retained decision", record.subject)))
        .child(steps).child(split(width, rank, replay, 0.40))
        .children(record.intelligence.as_ref().map(|frame| intelligence::correlation(frame, width)))
        .child(panel().gap(4.0).child(title("Original decision preserved"))
            .child(note("A recheck creates a separate result and keeps the recorded choice and evidence.")));
    if let Some((target, result)) = &state.result {
        if *target == id {
            view = view.child(panel().child(title("New check")).child(note(result)));
        }
    }
    view
}
