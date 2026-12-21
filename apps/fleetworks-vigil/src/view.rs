//! The Studio reads retained decisions. Only the separately labelled recheck
//! requests a new result, which never replaces the recorded one.
mod context;
mod home;
pub(super) mod traffic;

use chrono::DateTime;
use fleetworks_contracts::watch::{Kind, WindowReply, WindowRequest};
use fleetworks_launch::Action;
use fleetworks_ui::chart::{proportional_bar, Segment};
use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_ui::theme::*;
use rune::{Cx, El, ScrollSpec, TextStyle, Tx};

use super::{Confirm, ReturnPoint, Screen, WatchState};

const PAGE: usize = 12;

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
        .padding(16.0)
        .fill(hex(SURFACE_RAISED))
        .radius(12.0)
        .border_gradient(1.0, hex(METAL_EDGE_TOP), hex(METAL_EDGE_BOTTOM))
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
        state.confirmation = Some(consent.clone());
        tx.focus("watch-cancel", tx.focus_visible());
        tx.scroll_to_y("watch-scroll", 0.0);
    }
}
fn confirmation(state: &WatchState, consent: &Confirm) -> El {
    let description = match consent {
        Confirm::Scope => {
            let mut scopes = Vec::new();
            if state.files {scopes.push("File revisions and local checks inside the registered Embedded folder. Sensitive paths are excluded.")}
            if state.network {scopes.push("Interface counters, available sockets and registered job send attempts. No packet bodies.")}
            format!("{}\nSamples every five seconds until you stop, close Vigil or lose authorization. Retained observations remain available to this workspace. Adjust scope in Venture.",scopes.join("\n"))
        }
        Confirm::Refresh => "Contact Spamhaus for the public IP lists once. This sends no observed addresses.".to_owned(),
        Confirm::Lookup{id,sha256} => format!("Share only the following SHA-256 digest from record #{id} with CIRCL hashlookup once. A file digest may identify a private file.\n{sha256}"),
    };
    let mut actions = row().child(button("watch-cancel", "Cancel", WatchState::back));
    if state.can_confirm() && !state.pending {
        actions = actions.child(button(
            "watch-confirm",
            if matches!(consent, Confirm::Scope) {
                "Confirm scope and start"
            } else {
                "Allow once"
            },
            WatchState::confirm,
        ));
    }
    panel()
        .child(title("Review access"))
        .child(note(description))
        .child(actions)
}

fn destination(state: &WatchState, key: &str, name: &str, glyph: Glyph, screen: Screen) -> El {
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
    shell::icon_button::<WatchState>(
        key,
        name,
        glyph,
        active,
        shell::mint(),
        &kit(),
        move |s, tx| {
            if s.screen != screen {
                s.back.clear();
                s.open(screen, None, tx);
            }
        },
    )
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
    let rail_width = shell::rail_width(width);
    let header_height = if compact { 60.0 } else { 76.0 };
    let pad = if compact { 16.0 } else { 22.0 };
    let compact_dock = width < 1010.0;
    let dock_mode = state.context.filter(|_| state.confirmation.is_none());
    let inline_mode = dock_mode.filter(|_| !compact_dock);
    let sheet_mode = dock_mode.filter(|_| compact_dock && state.compact_context_open);
    let dock_width = if inline_mode.is_some() {
        context::OPEN_WIDTH
    } else {
        context::RAIL_WIDTH
    };
    let size = [
        width - rail_width - dock_width - 2.0 * pad,
        height - header_height - 2.0 * pad,
    ];
    let k = kit();
    let line = hex("#233037");
    let mut rail = shell::product_rail::<WatchState>(
        Destination::Vigil,
        rail_width,
        &k,
        WatchState::select_product,
    );
    let mut header = rune::row()
        .key("watch-header")
        .w_full()
        .h(header_height)
        .center_y()
        .px(pad)
        .pl(pad + (cx.titlebar_inset() - rail_width).max(0.0))
        .gap(5.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], line)
        .child(title("Vigil"))
        .child(rune::el().grow(1.0).h_full().window_drag());
    let mut body = stack().padding(pad).gap(16.0);
    if let Some(message) = &state.message {
        body = body.child(note(message));
    }
    if let Some(consent) = &state.confirmation {
        // Keep the consent flow isolated from app navigation and handoffs.
        rail = rail.inert().a11y_hidden();
        body = body.child(confirmation(state, consent));
    } else {
        if let Some(reply) = state.reply.as_ref().filter(|_| !state.stale()) {
            let mut instruments = row()
                .key("watch-instruments")
                .child(destination(
                    state,
                    "watch-current-view",
                    "Current",
                    Glyph::Vigil,
                    Screen::Current,
                ))
                .child(destination(
                    state,
                    "watch-files",
                    "Files",
                    Glyph::Files,
                    Screen::Files,
                ))
                .child(destination(
                    state,
                    "watch-network",
                    "Network",
                    Glyph::Network,
                    Screen::Network,
                ))
                .child(destination(
                    state,
                    "watch-tools",
                    "Tools",
                    Glyph::Tools,
                    Screen::Tools,
                ))
                .child(destination(
                    state,
                    "watch-studio",
                    "Vigil Studio",
                    Glyph::Studio,
                    Screen::Patterns,
                ));
            if state.screen != Screen::Current {
                instruments = instruments.children(home::monitoring(state, reply, true));
                body = body.child(note(&reply.snapshot.status));
            } else {
                instruments = instruments
                    .child(rune::el().grow(1.0))
                    .child(activity_strip(reply));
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
            if cfg!(target_os = "macos") {
                body = body.child(label(
                    "Partial coverage · socket visibility is unavailable on macOS.",
                    STATUS_WARN,
                ));
            }
            body = body.child(match state.screen {
                Screen::Tools => tools(state, reply),
                Screen::Investigate | Screen::Graph | Screen::Replay => detail(state, reply),
                _ => history(state, reply, size),
            });
        } else {
            body = body.child(home::disconnected(state, size));
        }
        header = header.child(shell::icon_button::<WatchState>(
            "watch-settings",
            "Settings",
            Glyph::Settings,
            false,
            shell::mint(),
            &k,
            |s, _| s.venture(Action::Settings),
        ));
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
    rune::row()
        .key("vigil-shell")
        .w_full()
        .h_full()
        .radial_gradient(
            [0.8, 0.14],
            [width * 0.64, height * 0.83],
            [(0.0, hex("#14292C")), (1.0, hex("#0B1117"))],
        )
        .child(rail)
        .child(
            rune::col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(header)
                .child(scroll),
        )
        .child(if let Some(mode) = inline_mode {
            context::pane(state, mode, false, dock_width)
        } else if state.confirmation.is_some() {
            rune::el().w(dock_width).inert().a11y_hidden()
        } else {
            context::rail(state, compact_dock)
        })
        .children(sheet_mode.map(|mode| context::sheet(state, mode)))
}

fn tools(state: &WatchState, reply: &WindowReply) -> El {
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
    let feed = snapshot.feed.trim();
    let provider_status = if feed.is_empty() {
        "Provider coverage unavailable".to_owned()
    } else {
        format!("Provider coverage · {feed}")
    };
    let mut tools = panel().child(title("Tools"))
        .children(policy_status.map(|status| note(status).key("watch-tools-policy-status")))
        .children(policy_inventory)
        .child(note(provider_status).key("watch-tools-provider-status"))
        .child(note("Independent local rules remain active when the local selector waits. A send attempt does not prove that a transfer succeeded."));
    if state.providers && reply.maintenance {
        tools = tools.child(row().child(button(
            "watch-refresh",
            "Refresh IP lists…",
            request(Confirm::Refresh),
        )));
    } else {
        tools = tools.child(note(
            "Internet actions unavailable. Review provider access in Venture.",
        ));
    }
    tools
}

fn history(state: &WatchState, reply: &WindowReply, size: [f32; 2]) -> El {
    let snapshot = &reply.snapshot;
    let rows: Vec<_> = snapshot
        .observations
        .iter()
        .rev()
        .filter(|record| {
            let matches = match state.screen {
                Screen::Files => matches!(
                    record.kind,
                    Kind::File | Kind::Removed | Kind::Lookup | Kind::Gap
                ),
                Screen::Network => matches!(
                    record.kind,
                    Kind::Socket | Kind::Interface | Kind::Request | Kind::Gap
                ),
                Screen::Patterns => record.decision.is_some() || record.kind == Kind::Gap,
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
    let mut list = stack().gap(18.0);
    if show_cover {
        list = list.child(home::connected(
            state,
            reply,
            &rows,
            [size[0], size[1] - 60.0],
        ));
    }
    let heading = match state.screen {
        Screen::Patterns => "Patterns · retained decisions",
        Screen::Files => "File revisions",
        Screen::Network => "Network activity",
        _ => "Current activity",
    };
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
            color: hex(ACCENT_DEEP),
            activate: None,
        },
    ];
    let mut summary = panel()
        .child(
            row()
                .child(title(heading))
                .child(rune::el().grow(1.0))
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
                        s.page = 0;
                    },
                )),
        )
        .child(proportional_bar(
            "watch-counts",
            "Visible records",
            &segments,
            &kit(),
        ))
        .child(note(format!(
            "{}   ·   {}   ·   {}",
            count_label(rows.len(), "record"),
            count_label(warnings, "unreviewed warning"),
            count_label(gaps, "coverage gap"),
        )));
    if show_cover || state.screen == Screen::Patterns {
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
        summary = summary
            .child(title("Security activity"))
            .child(note("Visible records by source, excluding coverage gaps"))
            .child(proportional_bar(
                "watch-sources",
                "Sources",
                &sources,
                &kit(),
            ))
            .child(
                row()
                    .child(button(
                        "watch-file-count",
                        &format!("Files · {files}"),
                        |s, tx| s.open(Screen::Files, None, tx),
                    ))
                    .child(button(
                        "watch-net-count",
                        &format!("Network · {network}"),
                        |s, tx| s.open(Screen::Network, None, tx),
                    )),
            );
    }
    if state.screen == Screen::Files {
        let classes = [
            (
                Kind::File,
                "changed",
                "file revision",
                "file revisions",
                shell::mint(),
            ),
            (
                Kind::Removed,
                "removed",
                "removed entry",
                "removed entries",
                hex("#83ACFF"),
            ),
            (
                Kind::Lookup,
                "lookup",
                "digest lookup",
                "digest lookups",
                hex(ACCENT_DEEP),
            ),
        ];
        let segments = classes.map(|(kind, key, singular, plural, color)| {
            let count = rows.iter().filter(|record| record.kind == kind).count();
            Segment::<WatchState> {
                key,
                label: if count == 1 { singular } else { plural },
                count: count as u64,
                color,
                activate: None,
            }
        });
        let labels = segments
            .iter()
            .map(|segment| format!("{} {}", segment.count, segment.label))
            .collect::<Vec<_>>()
            .join(" · ");
        summary = summary
            .child(title("File activity by record type"))
            .child(proportional_bar(
                "watch-file-types",
                "Retained file activity",
                &segments,
                &kit(),
            ))
            .child(note(labels));
    }
    list = list.child(summary);
    if state.screen == Screen::Network && !state.warnings_only {
        list = list.child(traffic::view(&state.traffic, snapshot));
    }
    if rows.is_empty() {
        return list.child(note("No matching observations retained in this view."));
    }
    let shown = if show_cover && page == 0 {
        home::RECENT
    } else {
        0
    };
    for record in rows.iter().skip(page * PAGE + shown).take(PAGE - shown) {
        let id = record.id;
        let key = format!("watch-observation-{id}");
        let opener = key.clone();
        let mut entry = panel()
            .child(
                row()
                    .child(button(&key, &format!("Investigate #{id}"), move |s, tx| {
                        s.investigate(id, opener.clone(), tx)
                    }))
                    .child(note(stamp(record.at_ms)))
                    .child(label(format!("{:?}", record.kind), ACCENT)),
            )
            .child(label(&record.subject, TEXT_PRIMARY));
        if let Some(warning) = &record.warning {
            entry = entry.child(label(
                format!(
                    "{} · {warning}",
                    if record.reviewed {
                        "Reviewed"
                    } else {
                        "Warning"
                    }
                ),
                STATUS_WARN,
            ));
        } else {
            entry = entry.child(note(&record.detail));
        }
        list = list.child(entry);
    }
    if show_cover && rows.len() <= PAGE {
        return list;
    }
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
    list.child(pages)
}

fn detail(state: &WatchState, reply: &WindowReply) -> El {
    let back = if matches!(state.screen, Screen::Graph | Screen::Replay) {
        "Back to finding"
    } else {
        "Back"
    };
    let mut body = stack().child(row().child(button("watch-back", back, WatchState::back)));
    let Some(record) = state.selected.and_then(|id| state.record(id)) else {
        return body.child(label(
            if state.pending {
                "Reading the selected record…"
            } else {
                "Partial coverage · this record expired or is unavailable."
            },
            STATUS_WARN,
        ));
    };
    let id = record.id;
    let heading = match state.screen {
        Screen::Graph => "Evidence graph",
        Screen::Replay => "Replay",
        _ => "Investigate",
    };
    let mut source = panel()
        .child(title(format!("{heading}   ·   #{id}   {}", record.subject)))
        .child(note(format!(
            "{}   ·   {:?}",
            stamp(record.at_ms),
            record.kind
        )))
        .child(label(&record.detail, TEXT_PRIMARY));
    if let Some(warning) = &record.warning {
        source = source.child(label(warning, STATUS_WARN));
    }
    if record.kind == Kind::Request {
        source = source.child(note("Registered send attempt · transfer outcome unknown"));
    } else if record.kind == Kind::Interface {
        source = source.child(note(format!(
            "Observed over {} ms · {} B sent · {} B received",
            record.duration_ms, record.sent, record.received,
        )));
    }
    for (caption, value) in [
        ("Host", &record.host),
        ("IP", &record.ip),
        ("App", &record.app),
        ("Job", &record.job_id),
        ("SHA-256", &record.sha256),
    ] {
        if let Some(value) = value {
            source = source.child(note(format!("{caption}   ·   {value}")));
        }
    }
    body = body.child(source);
    if state.screen == Screen::Investigate {
        let mut actions = row();
        for (key, caption, target) in [
            ("watch-graph", "Evidence graph", Screen::Graph),
            ("watch-replay", "Replay", Screen::Replay),
        ] {
            actions = actions.child(button(key, caption, move |s, tx| {
                s.back.push(ReturnPoint {
                    id,
                    screen: Screen::Investigate,
                    opener: key.into(),
                    page: 0,
                });
                s.open(target, Some(id), tx);
                tx.focus("watch-back", tx.focus_visible());
            }));
        }
        if reply.maintenance && record.warning.is_some() {
            let reviewed = record.reviewed;
            actions = actions.child(button(
                "watch-review",
                if reviewed {
                    "Mark unreviewed"
                } else {
                    "Mark reviewed"
                },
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
        return body.child(
            actions.child(button("watch-view-studio", "View in Studio", |s, _| {
                s.venture(Action::Studio)
            })),
        );
    }
    let Some(decision) = &record.decision else {
        return body.child(note("No decision was recorded for this observation."));
    };
    if state.screen == Screen::Graph {
        let graph = panel()
            .child(title("Recorded evidence links"))
            .child(note(format!("{} · {}", decision.selected.label(), decision.result)))
            .child(note("Arrows connect earlier observations to this decision. Shared attributes alone do not establish causation."));
        if decision.related.is_empty() {
            return body.child(graph.child(note("No earlier evidence was linked.")));
        }
        let mut links = stack().w(0.0).grow(1.0);
        for &related in &decision.related {
            let key = format!("watch-link-{related}");
            let opener = key.clone();
            let description = state.record(related).map_or_else(
                || "Outside this view · check retained history".to_owned(),
                |r| r.subject.clone(),
            );
            links = links.child(
                rune::row()
                    .center_y()
                    .gap(8.0)
                    .child(
                        panel()
                            .w(0.0)
                            .grow(1.0)
                            .child(
                                button(&key, &format!("Evidence #{related}"), move |s, tx| {
                                    s.investigate(related, opener.clone(), tx)
                                })
                                .self_start(),
                            )
                            .child(note(description)),
                    )
                    .child(label("→", ACCENT).a11y_hidden()),
            );
        }
        let selected_node = panel()
            .w(124.0)
            .min_w(124.0)
            .child(label(format!("Decision #{id}"), ACCENT))
            .child(note(decision.selected.label()));
        return body.child(
            graph.child(
                rune::row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(links)
                    .child(selected_node),
            ),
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
    body = body.child(steps);
    let mut replay = panel()
        .child(title(decision.selected.label()))
        .child(label(&decision.result, TEXT_PRIMARY))
        .child(note(format!("Recorded policy   ·   {}", decision.model)))
        .child(note(format!(
            "Ranked inputs   ·   {}",
            decision
                .ranked
                .iter()
                .map(|a| a.label())
                .collect::<Vec<_>>()
                .join("  /  ")
        )));
    if let Some(trace) = &decision.inference {
        replay = replay.child(note(format!("Receipt v{}   ·   {}   ·   cutoff #{}   ·   {:?}   ·   eligible mask {:#x}",trace.version,trace.feature_schema,trace.cutoff_id,trace.reason,trace.eligible_mask)))
            .child(note(format!("{} retained inputs   ·   {} observed gaps   ·   {} dropped by history limit   ·   {} dropped by bucket limit",trace.coverage.retained,trace.coverage.observed_gaps,trace.coverage.dropped_by_history_limit,trace.coverage.dropped_by_bucket_limit)));
        if let Some(hash) = &trace.checkpoint_sha256 {
            replay = replay.child(note(format!("Recorded checkpoint   ·   {hash}")));
        }
    } else {
        replay = replay.child(note("Legacy decision · no inference receipt retained."));
    }
    let action = decision.selected;
    if record.eligible().contains(&action) {
        replay = replay.child(row().child(button(
            "watch-check",
            "Recheck retained evidence",
            move |s, _| s.send(WindowRequest::Check { id, action }),
        )));
    }
    if let Some((target, result)) = &state.result {
        if *target == id {
            replay = replay.child(label(format!("New check   ·   {result}"), ACCENT));
        }
    }
    body.child(replay)
}
