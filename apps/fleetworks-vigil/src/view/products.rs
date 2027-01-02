//! Inspector for the same retained, filtered records as the Studio list.
//! Navigation is read-only. Only the second step of a Frontier review
//! requests a local check, and never an external lookup or a new sample.
mod guided;

use std::collections::BTreeMap;

use fleetworks_contracts::adaptive::{rank, Cue, Domain};
use fleetworks_contracts::watch::{
    nonempty, Action, Kind, Observation, WindowReply, WindowRequest,
};
use fleetworks_ui::discovery::Session;
use rune::El;

use super::{
    button, discovery, hex, home, kicker, label, note, observation_link, panel, row, split, stack,
    stamp, title, Screen, WatchState, MINT, STATUS_WARN, TEXT_PRIMARY, TEXT_SECONDARY,
};

const CHECKS: u32 = 6;
const LIMIT: usize = 6;
const WINDOW_MS: u64 = 600_000;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum Product {
    #[default]
    Discovery,
    Atlas,
    Pulse,
    Frontier,
    Synthesis,
}

#[derive(Default)]
pub(crate) struct Studio {
    pub(crate) product: Product,
    discovery: Session,
    edge: Option<u64>,
    jobs_only: bool,
    interval: Option<(u64, u64)>,
    review: Option<(u64, Action)>,
    requested: Vec<(u64, Action)>,
    stopped: bool,
    shadow: bool,
}

impl Studio {
    pub(crate) fn refresh_patterns(
        &mut self,
        previous: &WindowReply,
        next: &WindowReply,
        warnings_only: bool,
    ) {
        // New arrivals repaint a live investigation. A replacement window
        // must not inherit the previous window's choices or undo stack.
        if !guided::continuous(previous, next, warnings_only) {
            self.discovery = Session::default();
        }
    }

    pub(super) fn clear_selection(&mut self) {
        self.discovery = Session::default();
        self.edge = None;
        self.interval = None;
        self.review = None;
    }

    pub(crate) fn clear_review(&mut self) {
        self.review = None;
    }

    fn remaining(&self) -> u32 {
        if self.stopped {
            return 0;
        }
        CHECKS.saturating_sub(self.requested.len() as u32)
    }
}

// A tab can follow a selected point only when its product can represent
// that point. Never attribute a socket or an interface to a request host.
fn anchor(state: &WatchState, product: Product) -> Option<(u64, u64)> {
    if !matches!(product, Product::Atlas | Product::Pulse) {
        return None;
    }
    let record = guided::selected(state)?;
    match product {
        Product::Atlas
            if record.kind == Kind::Request
                && nonempty(&record.host).is_some()
                && (!state.studio.jobs_only || nonempty(&record.job_id).is_some()) => {}
        Product::Pulse if record.at_ms > 0 => {}
        _ => return None,
    }
    Some((record.id, record.at_ms))
}

fn window_end(latest: u64, time: u64) -> u64 {
    latest - latest.saturating_sub(time) / WINDOW_MS * WINDOW_MS
}

fn open_product(state: &mut WatchState, product: Product, target: Option<(u64, u64)>) {
    if let Some((id, time)) = target {
        if anchor(state, product) != target {
            return;
        }
        if product == Product::Atlas {
            state.studio.edge = Some(id);
        } else if product == Product::Pulse {
            let Some(reply) = &state.reply else {
                return;
            };
            let retained = reply
                .snapshot
                .observations
                .iter()
                .filter(|r| !state.warnings_only || r.warning.is_some());
            let latest = retained.clone().map(|r| r.at_ms).max().unwrap_or(time);
            let through = retained.map(|r| r.id).max().unwrap_or(id);
            let end = window_end(latest, time);
            state.studio.interval = Some((end, through));
        }
    }
    state.studio.product = product;
    state.studio.review = None;
}

pub(super) fn view(
    state: &WatchState,
    reply: &WindowReply,
    rows: &[&Observation],
    width: f32,
) -> El {
    let studio = &state.studio;
    let mut tabs = row().key("watch-products");
    for (name, key, product) in [
        ("Patterns", guided::TAB, Product::Discovery),
        ("Atlas", "watch-atlas", Product::Atlas),
        ("Pulse", "watch-pulse", Product::Pulse),
        ("Frontier", "watch-frontier", Product::Frontier),
        ("Synthesis", "watch-synthesis", Product::Synthesis),
    ] {
        let selected = product == studio.product;
        let target = anchor(state, product);
        let name = match target {
            Some((id, _)) => format!("{name} · #{id}"),
            None => name.to_owned(),
        };
        let tab = rune::row()
            .center()
            .px(16.0)
            .h(36.0)
            .radius(7.0)
            .fill(hex(if selected { "#1A4047" } else { "#121D29" }))
            .hover(hex("#24414D"))
            .child(label(
                name.clone(),
                if selected { MINT } else { TEXT_SECONDARY },
            ));
        tabs = tabs.child(
            home::action(tab, key, &name, move |s, tx| {
                open_product(s, product, target);
                tx.scroll_to_y("watch-scroll", 0.0);
            })
            .description(if selected { "Selected" } else { "Show product" }),
        );
    }
    let Some(latest) = rows.iter().max_by_key(|r| r.id) else {
        return tabs;
    };
    let gaps = rows.iter().filter(|r| r.kind == Kind::Gap).count();
    let warnings = rows
        .iter()
        .filter(|r| r.warning.is_some() && !r.reviewed)
        .count();
    let scope = if state.warnings_only {
        "Warnings filter"
    } else {
        "Retained history"
    };
    let records = super::count_label(rows.len(), "record");
    let summary = format!(
        "{scope} · {records} through #{} · To review {warnings} · Gaps {gaps}",
        latest.id
    );
    let time = stamp(latest.at_ms);
    let mut body = stack().child(if width < 720.0 {
        note(summary).description(time)
    } else {
        note(format!("{summary} · {time}"))
    });
    if let Some(after) = reply
        .snapshot
        .session_after_id
        .filter(|_| reply.snapshot.enabled)
    {
        body = body.child(note(format!(
            "Current monitoring began after #{after}. Earlier records are historical."
        )));
    }
    let product = match studio.product {
        Product::Atlas => atlas(studio, rows, width),
        Product::Pulse => pulse(studio, rows, width),
        Product::Frontier => {
            let scoped: Vec<_> = rows
                .iter()
                .copied()
                .filter(|r| {
                    !reply.snapshot.enabled
                        || reply
                            .snapshot
                            .session_after_id
                            .is_some_and(|after| r.id > after)
                })
                .take(32)
                .collect();
            frontier(state, &scoped, width)
        }
        Product::Synthesis => synthesis(state, rows, width),
        Product::Discovery => guided::view(state, rows, width),
    };
    let body = if studio.product == Product::Discovery {
        body.child(product).child(tabs)
    } else {
        body.child(tabs).child(product)
    };
    body.child(note("Studio uses deterministic summaries and ranking. Inspect a record’s Replay for its original policy receipt."))
}

fn inspect(rows: &[&Observation], prefix: &str) -> El {
    let mut links = row();
    for record in rows.iter().take(LIMIT) {
        links = links.child(observation_link(
            &format!("watch-{prefix}-{}", record.id),
            &format!("#{}", record.id),
            record.id,
        ));
    }
    if rows.len() > LIMIT {
        links = links.child(note(format!(
            "{} more in retained history",
            rows.len() - LIMIT
        )));
    }
    links
}

fn atlas(studio: &Studio, rows: &[&Observation], width: f32) -> El {
    // Each edge is a pair of fields on one request. No joins on wall clock,
    // filename, interface, or presumed ownership of network traffic.
    let mut edges = BTreeMap::new();
    let mut unresolved = 0;
    for &record in rows.iter().filter(|r| r.kind == Kind::Request) {
        let Some(host) = nonempty(&record.host) else {
            unresolved += 1;
            continue;
        };
        let job = nonempty(&record.job_id);
        if !studio.jobs_only || job.is_some() {
            edges
                .entry((job, host))
                .or_insert_with(Vec::new)
                .push(record);
        }
    }
    let mut groups: Vec<_> = edges.into_iter().collect();
    groups.sort_by_key(|(_, records)| std::cmp::Reverse(records.len()));
    // Keep the selected request reachable even beyond either six-item limit.
    if let Some(id) = studio.edge {
        if let Some(index) = groups
            .iter()
            .position(|(_, records)| records.iter().any(|r| r.id == id))
        {
            let records = &mut groups[index].1;
            if let Some(position) = records.iter().position(|record| record.id == id) {
                if position >= LIMIT {
                    records.swap(0, position);
                }
            }
            if index >= LIMIT {
                groups.swap(LIMIT - 1, index);
            }
        }
    }
    let mut graph = panel().key("watch-atlas-graph")
        .child(title("Registered requests and destinations"))
        .child(row().child(button("watch-atlas-filter", if studio.jobs_only { "All attempts" } else { "Known jobs only" }, |s, _| {
            s.studio.jobs_only = !s.studio.jobs_only;
            s.studio.edge = None;
        })).child(note(format!("{} groups · {unresolved} destinations missing", groups.len()))))
        .child(note("Solid lines connect observed fields on a send attempt. Other records remain independent."));
    let mut detail = panel().child(kicker("SELECTED EVIDENCE", MINT));
    let mut found = false;
    for (index, ((job, host), records)) in groups.iter().take(LIMIT).enumerate() {
        let id = records[0].id;
        let selected = studio.edge.map_or(index == 0, |selected| {
            records.iter().any(|r| r.id == selected)
        });
        let ink = if selected { "#E5B869" } else { MINT };
        let from = job.map_or_else(|| "Request · job unknown".into(), |id| format!("Job {id}"));
        let edge = row()
            .padding(10.0)
            .radius(7.0)
            .fill(hex("#172B36"))
            .child(label(&from, ink).w(0.0).grow(1.0))
            .child(rune::el().w(32.0).h(2.0).fill(hex(ink)).a11y_hidden())
            .child(label(*host, ink).w(0.0).grow(1.0))
            .child(note(format!("× {}", records.len())));
        graph = graph.child(home::action(
            edge,
            &format!("watch-edge-{id}"),
            &format!("{from} to {host}, {} attempts", records.len()),
            move |s, _| s.studio.edge = Some(id),
        ));
        if selected {
            found = true;
            detail = detail.child(title(*host)).child(note(from))
                .child(label(format!("{} attempts in {} retained records", records.len(), rows.len()), TEXT_PRIMARY))
                .child(inspect(records, "edge-source"))
                .child(note("Transfer outcome unknown. File references and interface bytes are independent."));
        }
    }
    if groups.len() > LIMIT {
        graph = graph.child(note(format!(
            "{} other groups omitted.",
            groups.len() - LIMIT
        )));
    }
    if !found {
        detail = detail.child(note(
            "No matching edge in this selection. Select a visible relationship to inspect it.",
        ));
    }
    split(width, graph, detail, 0.66)
}

fn compare_sources(current: &[&Observation], previous: &[&Observation]) -> El {
    let mut table = stack()
        .gap(4.0)
        .child(kicker("SOURCE · PREVIOUS / SELECTED", MINT));
    for (name, source) in [
        ("Files", Kind::File),
        ("Send attempts", Kind::Request),
        ("Interface samples", Kind::Interface),
        ("Socket snapshots", Kind::Socket),
        ("Lookups", Kind::Lookup),
    ] {
        let count = |window: &[&Observation]| {
            window
                .iter()
                .filter(|r| r.kind == source || (source == Kind::File && r.kind == Kind::Removed))
                .count()
        };
        let before = count(previous);
        let now = count(current);
        if before + now > 0 {
            let display = |n: usize| {
                if n == 0 {
                    "—".to_owned()
                } else {
                    n.to_string()
                }
            };
            table = table.child(note(format!(
                "{name} · {} / {}",
                display(before),
                display(now)
            )));
        }
    }
    table.child(note("— means no retained sample for this source."))
}

fn pulse(studio: &Studio, rows: &[&Observation], width: f32) -> El {
    let latest = rows.iter().map(|r| r.at_ms).max().unwrap_or_default();
    let cutoff = rows.iter().map(|r| r.id).max().unwrap_or_default();
    let (end, through) = studio.interval.unwrap_or((latest, cutoff));
    let mut chart = panel().key("watch-pulse-chart")
        .child(title("Activity by event time"))
        .child(note("Ten-minute windows ending at the stated UTC time · retained record counts. A gap limits visibility."))
        .child(note("F files · S send attempts · I interface samples · O other · / gaps"));
    let mut peak = 1;
    let mut bins = Vec::new();
    let last_bin = if latest.saturating_sub(end) >= LIMIT as u64 * WINDOW_MS {
        end
    } else {
        latest
    };
    for index in (0..LIMIT).rev() {
        let Some(time) = last_bin.checked_sub(index as u64 * WINDOW_MS) else {
            continue;
        };
        let mut counts = [0usize; 5];
        for r in rows
            .iter()
            .filter(|r| r.at_ms <= time && time - r.at_ms < WINDOW_MS)
        {
            counts[match r.kind {
                Kind::File | Kind::Removed => 0,
                Kind::Request => 1,
                Kind::Interface => 2,
                Kind::Gap => 4,
                _ => 3,
            }] += 1;
        }
        let total: usize = counts[..4].iter().sum();
        peak = peak.max(total);
        bins.push((time, counts, total));
    }
    for (time, [files, sends, interfaces, other, gaps], total) in bins {
        let caption = if total + gaps == 0 {
            format!("{} · No retained records", stamp(time))
        } else {
            format!(
                "{} · F {files}   S {sends}   I {interfaces}   O {other}   / {gaps}",
                stamp(time)
            )
        };
        let ink = if gaps > 0 {
            STATUS_WARN
        } else if end == time {
            MINT
        } else {
            TEXT_PRIMARY
        };
        let bar = stack()
            .gap(4.0)
            .child(label(&caption, ink))
            .child(discovery::record_bar(total, peak));
        chart = chart.child(home::action(
            bar,
            &format!("watch-bin-{time}"),
            &caption,
            move |s, _| {
                s.studio.interval = Some((time, cutoff));
            },
        ));
    }
    let mut selected = Vec::new();
    let mut previous = Vec::new();
    for &r in rows.iter().filter(|r| r.id <= through && r.at_ms <= end) {
        match (end - r.at_ms) / WINDOW_MS {
            0 => selected.push(r),
            1 => previous.push(r),
            _ => {}
        }
    }
    let mut detail = panel()
        .child(kicker("SELECTED WINDOW", MINT))
        .child(title(stamp(end)))
        .child(note(format!(
            "Ten minutes ending here · through arrival #{through}"
        )));
    if selected.is_empty() {
        detail = detail.child(note(
            "No records retained for this window. Activity is unknown.",
        ));
    } else {
        detail = detail
            .child(note(format!(
                "{} retained records including gaps",
                selected.len()
            )))
            .child(inspect(&selected, "interval"));
    }
    if previous.is_empty()
        || selected.is_empty()
        || previous
            .iter()
            .chain(&selected)
            .any(|r| r.kind == Kind::Gap)
    {
        detail = detail.child(note(
            "Comparison unavailable · missing window or recorded gap.",
        ));
    } else {
        detail = detail
            .child(note(format!(
                "Previous ten minutes · {} records",
                previous.len()
            )))
            .child(inspect(&previous, "previous"))
            .child(compare_sources(&selected, &previous));
    }
    // Arrival IDs are monotone, but wall-clock timestamps can move backwards.
    let mut high_water = 0;
    let mut delayed = 0;
    for record in rows.iter().rev().filter(|r| r.id <= through) {
        if record.at_ms < high_water && record.at_ms <= end && end - record.at_ms < WINDOW_MS {
            delayed += 1;
        }
        high_water = high_water.max(record.at_ms);
    }
    if delayed > 0 {
        detail = detail.child(note(format!("{delayed} arrivals have earlier timestamps than a preceding record. Clock changes are possible.")));
    }
    detail = detail.child(note("Counts describe retained records only. No calibrated baseline. See Network for measured bytes."));
    if studio.interval.is_some() {
        detail = detail.child(button("watch-pulse-latest", "Latest window", |s, _| {
            s.studio.interval = None
        }));
    }
    split(width, chart, detail, 0.66)
}

struct Proposal {
    id: u64,
    action: Action,
    cue: Cue,
}

fn proposals(studio: &Studio, rows: &[&Observation]) -> Vec<Proposal> {
    let mut proposals = Vec::new();
    // Limit enumeration independently of the runtime's history retention.
    for record in rows.iter().take(32) {
        for action in record.eligible() {
            if action == Action::Wait
                || record
                    .decision
                    .as_ref()
                    .is_some_and(|d| d.selected == action)
            {
                continue;
            }
            if action == Action::Baseline
                && record
                    .decision
                    .as_ref()
                    .and_then(|d| d.inference.as_ref()?.history_rows)
                    .is_none()
            {
                continue;
            }
            let id = record.id;
            let relationship = matches!(action, Action::LinkHost | Action::Destination);
            let temporal = matches!(action, Action::FileHistory | Action::Baseline);
            let earlier = rows
                .iter()
                .filter(|r| {
                    if r.id >= id || r.at_ms > record.at_ms {
                        return false;
                    }
                    match action {
                        Action::LinkHost | Action::Destination => {
                            matches!(r.kind, Kind::File | Kind::Request | Kind::Socket)
                                && nonempty(&record.host).is_some()
                                && r.host == record.host
                        }
                        Action::ReviewJob => {
                            r.kind == Kind::Request
                                && nonempty(&record.job_id).is_some()
                                && r.job_id == record.job_id
                        }
                        Action::Baseline | Action::FileHistory => {
                            r.kind == record.kind && r.subject == record.subject
                        }
                        Action::Applications => r.kind == Kind::Socket,
                        Action::Wait => false,
                    }
                })
                .count();
            proposals.push(Proposal {
                id,
                action,
                cue: Cue {
                    key: format!("{id}:{action:?}"),
                    support: 1 + earlier as u32,
                    cost: 1,
                    attempted: studio.requested.contains(&(id, action)),
                    relationship,
                    temporal,
                },
            });
        }
    }
    proposals
}

fn frontier(state: &WatchState, rows: &[&Observation], width: f32) -> El {
    let studio = &state.studio;
    let remaining = studio.remaining();
    let options = proposals(studio, rows);
    let cues: Vec<_> = options.iter().map(|p| p.cue.clone()).collect();
    let order = rank(Domain::Vigil, &cues, remaining);
    let mut list = panel().key("watch-frontier-list")
        .child(title("Investigation frontier"))
        .child(note(format!("{} ranked checks · latest {} eligible arrivals · one unit per request. Priority is a heuristic, uncertainty uncalibrated.", order.len(), rows.len().min(32))));
    if studio.stopped {
        list = list.child(label(
            "Exploration stopped. Monitoring and warnings are unchanged.",
            STATUS_WARN,
        ));
    } else if remaining == 0 {
        list = list.child(note("Check budget exhausted."));
    } else if order.is_empty() {
        list = list.child(note(
            "No eligible untried checks. Wait for more evidence or review history.",
        ));
    }
    for (position, &index) in order.iter().take(LIMIT).enumerate() {
        let Proposal { id, action, cue } = &options[index];
        let (id, action) = (*id, *action);
        let key = format!("watch-proposal-{id}-{action:?}");
        let caption = format!("{}. {} · #{id}", position + 1, action.label());
        let choice = stack()
            .gap(3.0)
            .padding(10.0)
            .fill(hex("#172B36"))
            .radius(7.0)
            .child(label(&caption, MINT))
            .child(note(format!(
                "{} supporting records · 1 check · Review",
                cue.support
            )));
        let opener = key.clone();
        list = list.child(home::action(choice, &key, &caption, move |s, tx| {
            if s.studio.remaining() > 0
                && s.record(id).is_some_and(|r| r.eligible().contains(&action))
            {
                s.investigate(id, opener.clone(), tx);
                s.studio.review = Some((id, action));
            }
        }));
    }
    let mut detail = panel().child(kicker("CHECK BUDGET", MINT))
        .child(title(format!("{remaining} / {CHECKS} available")))
        .child(note("Review a proposal before requesting a retained check. No new sampling. Waiting spends no checks."))
        .child(note("Support includes the selected record and earlier matching cues. The local check independently verifies available history."));
    for &(id, action) in &studio.requested {
        if rows.iter().any(|r| r.id == id) {
            detail = detail.child(note(format!("Requested · #{id} · {}", action.label())));
        }
    }
    if remaining > 0 {
        detail = detail.child(button(
            "watch-stop-exploration",
            "Stop exploration",
            |s, _| {
                s.studio.stopped = true;
                s.studio.shadow = false;
                s.studio.review = None;
            },
        ));
    } else {
        detail = detail.child(button(
            "watch-new-exploration",
            "New exploration",
            |s, _| {
                s.studio.requested.clear();
                s.studio.stopped = false;
                s.studio.review = None;
            },
        ));
    }
    if remaining > 0 && !fleetworks_contracts::adaptive::shadow_available() {
        detail = detail.child(note(
            "Local shadow unavailable · deterministic ranking only.",
        ));
    } else if remaining > 0 {
        detail = detail.child(button(
            "watch-shadow",
            if studio.shadow {
                "Disable shadow"
            } else {
                "Enable local shadow"
            },
            |s, _| {
                s.studio.shadow = !s.studio.shadow;
            },
        ));
        if studio.shadow && !rows.is_empty() {
            let mut events: Vec<_> = rows.iter().take(33).copied().cloned().collect();
            events.sort_by_key(|r| r.id);
            detail = detail.child(note(fleetworks_contracts::adaptive::vigil_shadow(&events)));
        } else if studio.shadow {
            detail = detail.child(note("Shadow enabled · no eligible observations to score."));
        } else {
            detail = detail.child(note("Experimental shadow off. Scoring is local and cannot change the order or run a check."));
        }
    }
    split(width, list, detail, 0.66)
}

pub(super) fn review(state: &WatchState, record: &Observation) -> Option<El> {
    let (id, action) = state.studio.review?;
    if record.id != id
        || !state
            .back
            .last()
            .is_some_and(|point| point.screen == Screen::Patterns)
        || state.studio.product != Product::Frontier
    {
        return None;
    }
    let card = panel().key("watch-proposal-review")
        .child(kicker("REVIEW NEXT CHECK", MINT))
        .child(title(format!("{} · #{id}", action.label())))
        .child(note("One local read-only check against retained evidence. The original decision stays unchanged."));
    if state.studio.requested.contains(&(id, action)) {
        let result = state.result.as_ref().filter(|(target, _)| *target == id);
        return Some(card.child(note(result.map_or(
            if state.pending {
                "Check pending…"
            } else {
                "No check result retained."
            },
            |(_, text)| text.as_str(),
        ))));
    }
    if state.studio.remaining() == 0 || !record.eligible().contains(&action) {
        return Some(card.child(note("Check unavailable.")));
    }
    if state.pending {
        return Some(card.child(note("Waiting for a fresh status…")));
    }
    Some(card.child(button(
        "watch-run-proposal",
        "Run retained check",
        move |s, _| {
            if s.pending
                || s.studio.review != Some((id, action))
                || s.studio.remaining() == 0
                || s.selected != Some(id)
                || s.studio.requested.contains(&(id, action))
                || !s.record(id).is_some_and(|r| r.eligible().contains(&action))
            {
                return;
            }
            s.send(WindowRequest::Check { id, action });
            if s.pending {
                s.result = None;
                s.studio.requested.push((id, action));
            }
        },
    )))
}

fn synthesis(state: &WatchState, rows: &[&Observation], width: f32) -> El {
    let mut brief = panel()
        .key("watch-synthesis-brief")
        .child(title("Activity brief"))
        .child(note(
            "Latest retained findings in arrival order. Event times can arrive out of sequence.",
        ));
    let findings: Vec<_> = rows
        .iter()
        .copied()
        .filter(|r| {
            r.warning.is_some()
                || r.kind == Kind::Gap
                || r.decision.as_ref().is_some_and(|d| !d.result.is_empty())
        })
        .take(3)
        .collect();
    if findings.is_empty() {
        brief = brief.child(note(
            "No recorded check results, gaps or warnings in this selection.",
        ));
    }
    for record in findings.into_iter().rev() {
        let id = record.id;
        let text = record
            .warning
            .as_deref()
            .or_else(|| record.decision.as_ref().map(|d| d.result.as_str()))
            .unwrap_or(&record.subject);
        brief = brief.child(
            row()
                .child(observation_link(
                    &format!("watch-brief-{id}"),
                    &format!("#{id}"),
                    id,
                ))
                .child(
                    stack()
                        .w(0.0)
                        .grow(1.0)
                        .gap(3.0)
                        .child(note(stamp(record.at_ms)))
                        .child(label(
                            text,
                            if record.warning.is_some() {
                                STATUS_WARN
                            } else {
                                TEXT_PRIMARY
                            },
                        )),
                ),
        );
    }
    let detail = panel().child(kicker("COVERAGE AND LIMITS", MINT))
        .child(note("Attempts do not prove transfer. File changes and network records remain independent without explicit links. Missing records cannot establish inactivity."))
        .child(button("watch-brief-next", "Review next check", |s, tx| {
            s.studio.product = Product::Frontier;
            tx.focus("watch-frontier", tx.focus_visible());
            tx.scroll_into_view("watch-frontier");
        }));
    stack()
        .child(split(width, brief, detail, 0.66))
        .child(discovery::view(rows, state.warnings_only))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_follows_the_exact_record_across_window_boundaries() {
        let latest = 10 * WINDOW_MS;
        for time in [
            1,
            WINDOW_MS - 1,
            WINDOW_MS,
            WINDOW_MS + 1,
            latest - 1,
            latest,
        ] {
            let end = window_end(latest, time);
            assert!(time <= end && end - time < WINDOW_MS);
            assert_eq!((latest - end) % WINDOW_MS, 0);
        }
    }
}
