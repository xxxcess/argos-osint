//! The Studio reads retained decisions. Only the separately labelled recheck
//! requests a new result, which never replaces the recorded one.
use chrono::DateTime;
use fleetworks_contracts::watch::{Kind, WindowReply, WindowRequest};
use fleetworks_launch::Action;
use fleetworks_ui::chart::{proportional_bar, Segment};
use fleetworks_ui::icons;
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

pub(super) fn view(state: &WatchState, _: &mut Cx<WatchState>) -> El {
    let mut bar = row()
        .child(rune::icon(&icons::WATCH, 24.0).color(hex(ACCENT)))
        .child(title("Vigil"))
        .child(rune::el().grow(1.0));
    if state.unregistered {
        bar = bar.child(label("Offline", TEXT_SECONDARY));
    } else if let Some(reply) = &state.reply {
        bar = bar.child(label(
            &reply.snapshot.status,
            if reply.snapshot.enabled {
                STATUS_OK
            } else {
                TEXT_SECONDARY
            },
        ));
        if state.confirmation.is_none() {
            if reply.owned {
                bar = bar.child(button("watch-stop", "Stop Vigil", |s, _| {
                    s.send(WindowRequest::Stop)
                }));
            } else if reply.maintenance
                && state.retain_history
                && !reply.snapshot.enabled
                && (state.files || state.network)
            {
                bar = bar.child(button(
                    "watch-start",
                    "Start Vigil",
                    request(Confirm::Scope),
                ));
            }
        }
    }
    if state.confirmation.is_none() {
        bar = bar.child(button("watch-settings", "Settings", |s, _| {
            s.venture(Action::Settings)
        }));
    }
    let mut body = stack().padding(20.0).gap(16.0);
    if let Some(message) = &state.message {
        body = body.child(note(message));
    }
    if state.unregistered {
        body = body
            .child(panel()
                .child(row()
                    .child(rune::icon(&icons::SHIELD_CHECK, 22.0).color(hex(ACCENT)))
                    .child(title("Monitoring is off")))
                .child(label("Vigil can trace file changes and network activity in a registered Embedded workspace.", TEXT_PRIMARY))
                .child(note("This window has no workspace connection. Vigil is not collecting activity or reading saved observations.")))
            .child(panel()
                .child(title("Connect through Venture"))
                .child(label("1. In Venture, start the Embedded backend. If it is missing, check Applications → Downloads for workstation packs.", TEXT_PRIMARY))
                .child(label("2. Register the workspace, then launch Vigil again from Venture so it opens with that workspace’s access.", TEXT_PRIMARY))
                .child(note("Monitoring starts only after you review and confirm the scope in Vigil."))
                .child(row().child(button("watch-venture", "Return to Venture", |s, _| s.venture(Action::Open)))));
    } else if let Some(consent) = &state.confirmation {
        body = body.child(confirmation(state, consent));
    } else if let Some(reply) = &state.reply {
        let mut nav = row();
        for (key, caption, target) in [
            ("watch-current-view", "Current", Screen::Current),
            ("watch-files", "Files", Screen::Files),
            ("watch-network", "Network", Screen::Network),
            ("watch-tools", "Tools", Screen::Tools),
            ("watch-studio", "Vigil Studio", Screen::Patterns),
        ] {
            let tab = button(key, caption, move |s, tx| {
                s.back.clear();
                s.open(target, None, tx);
            });
            let active = target == state.screen
                || (target == Screen::Patterns
                    && matches!(state.screen, Screen::Graph | Screen::Replay));
            nav = nav.child(if active {
                tab.border(1.5, hex(ACCENT))
            } else {
                tab
            });
        }
        body = body.child(nav);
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
            _ => history(state, reply),
        });
    } else if state.failed {
        body = body.child(panel().child(title("Registered connection unavailable"))
            .child(note("Open Venture, connect the matching Embedded workspace and check activity access. Collection requires fresh confirmation after a disconnect."))
            .child(row().child(button("watch-retry","Retry",|s,_|s.send(WindowRequest::Status)))));
    } else {
        body = body.child(note("Checking this workspace’s access…"));
    }
    stack()
        .h_full()
        .fill(hex(BACKGROUND))
        .gap(0.0)
        .child(bar.fill(hex(SURFACE)).padding(16.0))
        .child(
            stack()
                .key("watch-scroll")
                .min_h(0.0)
                .grow(1.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_anchor()
                .child(body),
        )
}

fn tools(state: &WatchState, reply: &WindowReply) -> El {
    let mut tools = panel().child(title("Tools")).child(note(&reply.snapshot.model))
        .child(note(format!("Provider coverage · {}", reply.snapshot.feed)))
        .child(note("Independent local rules remain active when the local selector waits. A send attempt does not prove that a transfer succeeded."));
    if let Some(policy) = &reply.snapshot.policy_inventory {
        tools = tools.child(note(match &policy.loaded_sha256 {
            Some(hash) => format!("Loaded policy SHA-256 · {hash}"),
            None => "Policy unavailable · local mandatory rules only".into(),
        }));
    }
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

fn history(state: &WatchState, reply: &WindowReply) -> El {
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
    let mut list = stack();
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
            "{} records   ·   {warnings} unreviewed warnings   ·   {gaps} coverage gaps",
            rows.len()
        )));
    if state.screen == Screen::Patterns {
        for hour in snapshot.hours.iter().rev().take(4) {
            summary = summary.child(note(format!(
                "{}   ·   {}   ·   {} B sent   ·   {} B received   ·   {} samples",
                stamp(hour.start_ms),
                hour.subject,
                hour.sent,
                hour.received,
                hour.samples
            )));
        }
        summary = summary.child(note(
            "Hourly counters are per interface. Tunnel and host traffic may overlap.",
        ));
    }
    list = list.child(summary);
    if rows.is_empty() {
        return list.child(note("No matching observations retained in this view."));
    }
    let page = state.page.min((rows.len() - 1) / PAGE);
    for record in rows.iter().skip(page * PAGE).take(PAGE) {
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
        Screen::Graph => "Threat graph",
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
            ("watch-graph", "Threat graph", Screen::Graph),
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
        let mut graph = panel().child(title("Recorded evidence links")).child(note("Each arrow leads from earlier evidence to the selected decision. Shared attributes alone do not establish causation."));
        if decision.related.is_empty() {
            graph = graph.child(note("No earlier evidence was linked."));
        }
        for &related in &decision.related {
            let key = format!("watch-link-{related}");
            let opener = key.clone();
            let description = state.record(related).map_or_else(
                || "Outside this view · check retained history".to_owned(),
                |r| r.subject.clone(),
            );
            graph = graph
                .child(
                    row()
                        .child(button(&key, &format!("#{related}"), move |s, tx| {
                            s.investigate(related, opener.clone(), tx)
                        }))
                        .child(label(format!("→   #{id}"), ACCENT)),
                )
                .child(note(description));
        }
        return body.child(graph);
    }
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
