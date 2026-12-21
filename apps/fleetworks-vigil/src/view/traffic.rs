//! Hourly rollups represent one interface at a time. Raw samples can span
//! hours, and the retained observation list may cover less than the rollup.

use fleetworks_contracts::watch::{Hour, Kind, Snapshot};
use rune::El;

use super::{button, hex, note, panel, row, stamp, title};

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

pub(super) fn view(selection: &Selection, snapshot: &Snapshot) -> El {
    let mut body = panel().child(title("Network traffic"));
    let available = || snapshot.hours.iter().filter(|hour| hour.samples > 0);
    let Some(latest) = available().map(|hour| hour.start_ms).max() else {
        return body.child(note("No hourly traffic samples available."));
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
    if let Some(hour) = selected {
        body = body.child(evidence(hour, snapshot));
    }
    body.child(note(
        "Interfaces can overlap. Missing intervals have no measured value.",
    ))
}

fn evidence(hour: &Hour, snapshot: &Snapshot) -> El {
    let latest = hour.start_ms.saturating_add(HOUR_MS);
    let mut evidence = panel()
        .key("watch-hour-evidence")
        .child(title(format!(
            "Selected interval · {}",
            stamp(hour.start_ms)
        )))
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
