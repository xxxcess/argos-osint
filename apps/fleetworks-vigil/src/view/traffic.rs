//! Hourly rollups represent one interface at a time. Raw samples can span
//! hours, and the retained observation list may cover less than the rollup.

use fleetworks_contracts::watch::{Hour, Kind, Snapshot};
use rune::El;

use super::{
    button, headline, hex, kicker, note, panel, row, split, stamp, title, STATUS_WARN,
    TEXT_PRIMARY, TEXT_SECONDARY,
};

const HOUR_MS: u64 = 3_600_000;
const SENT: &str = "#E5B869";
const RECEIVED: &str = "#83ACFF";

#[derive(Default)]
pub(crate) struct Selection {
    interface: Option<String>,
    hour: Option<u64>,
    day: bool,
    table: bool,
}

fn size(rollup: &Hour) -> u128 {
    u128::from(rollup.sent) + u128::from(rollup.received)
}

fn sample_totals(rollup: &Hour) -> String {
    format!(
        "{} B sent · {} B received · {} {}",
        rollup.sent,
        rollup.received,
        rollup.samples,
        if rollup.samples == 1 {
            "sample"
        } else {
            "samples"
        }
    )
}

fn chart(rollup: &Hour, scale: u128) -> El {
    let ratio = |count: u128| (count as f64 / scale.max(1) as f64) as f32;
    let mut bar = rune::row()
        .w_full()
        .h(9.0)
        .radius(4.0)
        .fill(hex("#233037"))
        .a11y_hidden();
    for (count, color) in [(rollup.sent, SENT), (rollup.received, RECEIVED)] {
        if count > 0 {
            bar = bar.child(
                rune::el()
                    .w(0.0)
                    .min_w(0.0)
                    .grow(ratio(u128::from(count)))
                    .h_full()
                    .fill(hex(color)),
            );
        }
    }
    let remainder = scale.saturating_sub(size(rollup));
    if remainder > 0 {
        bar = bar.child(rune::el().w(0.0).min_w(0.0).grow(ratio(remainder)));
    }
    bar
}

pub(super) fn view(selection: &Selection, snapshot: &Snapshot, width: f32) -> El {
    let mut body = panel().child(kicker("NETWORK TRAFFIC BY HOUR", TEXT_SECONDARY));
    let available = || snapshot.hours.iter().filter(|hour| hour.samples > 0);
    let Some(latest) = available().map(|hour| hour.start_ms).max() else {
        let empty = super::stack()
            .gap(6.0)
            .min_h(118.0)
            .center()
            .border_sides([1.0, 0.0, 1.0, 0.0], hex("#263947"))
            .child(title("No hourly traffic samples available."))
            .child(note("No chart can be calculated yet."));
        let records = snapshot
            .observations
            .iter()
            .filter(|r| matches!(r.kind, Kind::Socket | Kind::Interface | Kind::Request));
        let warnings = records
            .clone()
            .filter(|r| r.warning.is_some() && !r.reviewed)
            .count();
        let reviewed = records
            .clone()
            .filter(|r| r.warning.is_some() && r.reviewed)
            .count();
        let total = records.count();
        let summary = panel()
            .child(kicker("RETAINED NETWORK RECORDS", TEXT_SECONDARY))
            .child(
                rune::col()
                    .size(104.0, 104.0)
                    .radius(52.0)
                    .center()
                    .self_center()
                    .border(6.0, hex(if warnings > 0 { STATUS_WARN } else { "#294B59" }))
                    .child(headline(total.to_string()))
                    .child(note(if total == 1 { "record" } else { "records" })),
            )
            .child(
                row()
                    .child(note(format!("{warnings} need review")).color(hex(STATUS_WARN)))
                    .child(rune::el().grow(1.0))
                    .child(note(format!("{reviewed} reviewed"))),
            );
        return split(
            width,
            body.child(empty)
                .child(note(
                    "Interface totals may overlap with tunnel and host traffic.",
                ))
                .child(
                    note("Missing samples have no measured traffic value.").color(hex(STATUS_WARN)),
                ),
            summary,
            0.66,
        );
    };
    let mut interfaces: Vec<&str> = available().map(|hour| hour.subject.as_str()).collect();
    interfaces.sort_unstable();
    interfaces.dedup();
    let current = selection
        .interface
        .as_deref()
        .and_then(|interface| interfaces.iter().position(|subject| *subject == interface))
        .unwrap_or_else(|| {
            interfaces
                .iter()
                .position(|subject| {
                    available().any(|hour| hour.start_ms == latest && hour.subject == *subject)
                })
                .unwrap_or(0)
        });
    let interface = interfaces[current];
    let count = if selection.day { 24 } else { 4 };
    let from = latest.saturating_sub((count - 1) * HOUR_MS);
    let mut hours: Vec<_> = available()
        .filter(|hour| hour.subject == interface && hour.start_ms >= from)
        .collect();
    hours.sort_unstable_by_key(|hour| std::cmp::Reverse(hour.start_ms));
    let selected = selection
        .hour
        .and_then(|id| hours.iter().copied().find(|hour| hour.start_ms == id))
        .or_else(|| hours.first().copied());

    let mut controls = row().child(note(format!("Interface · {interface}")));
    for (key, caption, item) in [
        (
            "watch-interface-previous",
            "Previous interface",
            current.checked_sub(1),
        ),
        ("watch-interface-next", "Next interface", Some(current + 1)),
    ] {
        if let Some(value) = item.and_then(|index| interfaces.get(index)) {
            let subject = (*value).to_owned();
            controls = controls.child(button(key, caption, move |s, _| {
                s.traffic.interface = Some(subject.clone());
                s.traffic.hour = None;
            }));
        }
    }
    body = body.child(controls).child(
        row()
            .child(button(
                "watch-traffic-range",
                if selection.day {
                    "Show latest 4 hours"
                } else {
                    "Show latest 24 hours"
                },
                |s, _| {
                    s.traffic.day = !s.traffic.day;
                },
            ))
            .child(button(
                "watch-traffic-format",
                if selection.table {
                    "Show chart"
                } else {
                    "Show table"
                },
                |s, _| {
                    s.traffic.table = !s.traffic.table;
                },
            )),
    );
    body = body.child(note(format!(
        "{count} hourly intervals through {} · {} sampled · bytes per interface",
        stamp(latest),
        hours.len(),
    )));
    if hours.is_empty() {
        return body.child(note(
            "No samples for this interface in the selected interval.",
        ));
    }
    if !selection.table {
        body = body.child(
            row()
                .child(note("● Sent").color(hex(SENT)))
                .child(note("● Received").color(hex(RECEIVED))),
        );
    }
    let scale = hours.iter().map(|hour| size(hour)).max().unwrap_or(0);
    if width >= 720.0 && !selection.day && !selection.table {
        body = body.child(tall_chart(
            &hours,
            from,
            scale,
            selected.map(|hour| hour.start_ms),
        ));
    } else {
        for hour in &hours {
            let start = hour.start_ms;
            let active = selected.is_some_and(|selected| selected.start_ms == start);
            body = body.child(
                row()
                    .child(
                        button(
                            &format!("watch-hour-{start}"),
                            &stamp(start),
                            move |s, tx| {
                                s.traffic.hour = Some(start);
                                tx.scroll_into_view("watch-hour-evidence");
                            },
                        )
                        .description(if active {
                            "Selected interval"
                        } else {
                            "Inspect interval"
                        }),
                    )
                    .child(note(sample_totals(hour))),
            );
            if !selection.table {
                body = body.child(chart(hour, scale));
            }
        }
    }
    body = body.child(note(
        "Interfaces can overlap. Missing intervals have no measured value.",
    ));
    if let Some(hour) = selected {
        body = split(width, body, evidence(hour, snapshot), 0.67);
    }
    super::stack().gap(14.0).child(body).child(
        panel()
            .child(kicker("SAMPLE SCOPE & COVERAGE", "#63EDDB"))
            .child(note(if cfg!(target_os = "macos") {
                "Socket visibility is unavailable on macOS."
            } else {
                "Interface counters represent bytes sampled on the selected interface."
            }))
            .child(note(
                "Counters do not identify destinations, processes or transfer content.",
            )),
    )
}

fn tall_chart(hours: &[&Hour], from: u64, scale: u128, selected: Option<u64>) -> El {
    let scale_label = format!("Shared scale · 0 to {scale} B");
    let mut chart = rune::row().w_full().min_w(0.0).gap(10.0).items_end();
    for offset in 0..4 {
        let start = from.saturating_add(offset * HOUR_MS);
        let clock = i64::try_from(start)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(
                || "Time unavailable".to_owned(),
                |time| time.format("%H:%M").to_string(),
            );
        let hour = hours.iter().copied().find(|hour| hour.start_ms == start);
        let mut column = rune::col()
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .h(188.0)
            .items_center()
            .gap(5.0)
            .justify_end();
        if let Some(hour) = hour {
            for (bytes, color) in [(hour.sent, SENT), (hour.received, RECEIVED)] {
                if bytes > 0 {
                    let height = (145.0 * bytes as f64 / scale.max(1) as f64) as f32;
                    column = column.child(
                        rune::el()
                            .w(33.0)
                            .h(height)
                            .radius(3.0)
                            .fill(hex(color))
                            .a11y_hidden(),
                    );
                }
            }
            if size(hour) == 0 {
                column = column.child(note("0 B"));
            }
            let label = format!("{} · {}", stamp(start), sample_totals(hour));
            chart = chart.child(super::home::action(
                column.child(note(clock).color(hex(if selected == Some(start) {
                    "#63EDDB"
                } else {
                    TEXT_PRIMARY
                }))),
                &format!("watch-hour-{start}"),
                &label,
                move |s, _| s.traffic.hour = Some(start),
            ));
        } else {
            chart = chart.child(column.child(note("Not sampled")).child(note(clock)));
        }
    }
    super::stack()
        .gap(3.0)
        .key("watch-hour-chart")
        .child(note(scale_label))
        .child(chart.border_sides([1.0, 0.0, 1.0, 0.0], hex("#263947")))
}

fn evidence(hour: &Hour, snapshot: &Snapshot) -> El {
    let latest = hour.start_ms.saturating_add(HOUR_MS);
    let mut evidence = panel()
        .key("watch-hour-evidence")
        .child(kicker("SELECTED HOUR", TEXT_SECONDARY))
        .child(title(stamp(hour.start_ms)))
        .child(note(format!("Interface · {}", hour.subject)))
        .child(kicker("RECEIVED", RECEIVED))
        .child(headline(format!("{} B", hour.received)))
        .child(kicker("SENT", SENT))
        .child(headline(format!("{} B", hour.sent)))
        .child(note(sample_totals(hour)))
        .child(note(format!("{} ms of sampled coverage", hour.duration_ms)));
    let mut count = 0;
    for record in snapshot.observations.iter().rev().filter(|record| {
        record.kind == Kind::Interface
            && record.subject == hour.subject
            && (1..=HOUR_MS).contains(&record.duration_ms)
            && record.at_ms > hour.start_ms
            && record
                .at_ms
                .checked_sub(record.duration_ms)
                .is_some_and(|start| start < latest)
    }) {
        count += 1;
        if count > 8 {
            continue;
        }
        let id = record.id;
        let key = format!("watch-traffic-source-{id}");
        let opener = key.clone();
        evidence = evidence.child(
            row()
                .child(button(
                    &key,
                    &format!("Inspect sample #{id}"),
                    move |s, tx| {
                        s.investigate(id, opener.clone(), tx);
                    },
                ))
                .child(note(stamp(record.at_ms))),
        );
    }
    if count == 0 {
        evidence = evidence.child(note(
            "Individual samples are unavailable in retained observations.",
        ));
    } else if count > 8 {
        evidence = evidence.child(note(format!(
            "Showing the latest 8 of {count} retained samples overlapping this interval."
        )));
    }
    evidence
}
