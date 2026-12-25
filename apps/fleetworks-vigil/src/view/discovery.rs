//! Complementary visual views of the current authorized, filtered Studio rows.
//! Charts report retained records, not a reconstruction of missing activity.
use std::collections::BTreeMap;

use fleetworks_contracts::visual_discovery::{select, Candidate, Family};
use fleetworks_contracts::watch::{Kind, Observation};
use rune::{El, TextStyle};

use super::{
    hex, label, note, observation_link, panel, row, stack, stamp, title, STATUS_WARN, TEXT_PRIMARY,
    TEXT_SECONDARY,
};

const BIN_MS: u64 = 600_000;
const BINS: usize = 6;
const SOURCES: [&str; 6] = [
    "File changes",
    "Interface samples",
    "Socket snapshots",
    "Registered sends",
    "Lookup records",
    "Coverage gaps",
];
const GAP: usize = 5;
const MAX_HOSTS: usize = 4;
const MAX_VIEWS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lens {
    Coverage,
    Destinations,
    Timeline,
    Sources,
}

const LENSES: [Lens; 4] = [
    Lens::Coverage,
    Lens::Destinations,
    Lens::Timeline,
    Lens::Sources,
];

#[derive(Debug, Default)]
struct Group {
    count: usize,
    latest_id: u64,
}

impl Group {
    fn add(&mut self, id: u64) {
        self.count += 1;
        self.latest_id = self.latest_id.max(id);
    }
}

#[derive(Debug, Default)]
struct Summary {
    total: usize,
    last_ms: Option<u64>,
    counts: [usize; SOURCES.len()],
    time: [[usize; BINS]; SOURCES.len()],
    hosts: BTreeMap<String, Group>,
    unknown_host: Group,
    gaps: Group,
}

fn source(kind: Kind) -> usize {
    match kind {
        Kind::File | Kind::Removed => 0,
        Kind::Interface => 1,
        Kind::Socket => 2,
        Kind::Request => 3,
        Kind::Lookup => 4,
        Kind::Gap => GAP,
    }
}

impl Summary {
    fn from_rows(rows: &[&Observation]) -> Self {
        let mut summary = Self {
            total: rows.len(),
            last_ms: rows.iter().map(|record| record.at_ms).max(),
            ..Self::default()
        };
        for record in rows {
            let kind = source(record.kind);
            summary.counts[kind] += 1;
            if let Some(last) = summary.last_ms {
                let age = (last - record.at_ms) / BIN_MS;
                if age < BINS as u64 {
                    summary.time[kind][BINS - 1 - age as usize] += 1;
                }
            }
            // This is the destination recorded by the executor. Never use
            // file references, interface counters or sockets as send attempts.
            if record.kind == Kind::Request {
                match record.host.as_deref().filter(|host| !host.is_empty()) {
                    Some(host) => summary
                        .hosts
                        .entry(host.to_owned())
                        .or_default()
                        .add(record.id),
                    None => summary.unknown_host.add(record.id),
                }
            } else if record.kind == Kind::Gap {
                summary.gaps.add(record.id);
            }
        }
        summary
    }

    fn occupied_bins(&self) -> usize {
        (0..BINS)
            .filter(|bin| self.time.iter().any(|counts| counts[*bin] > 0))
            .count()
    }

    fn candidates(&self, warnings_only: bool) -> Vec<Candidate> {
        let scope = if warnings_only { "warnings" } else { "all" };
        let named_host_count: usize = self.hosts.values().map(|group| group.count).sum();
        let time_count: usize = self.time.iter().flatten().sum();
        // Unknown destinations are a coverage issue if no named destinations
        // can be compared. Otherwise the destination chart reports this count.
        let coverage = self.gaps.count
            + if self.hosts.is_empty() {
                self.unknown_host.count
            } else {
                0
            };
        let sources = self.counts.iter().filter(|count| **count > 0).count();
        LENSES
            .iter()
            .map(|lens| {
                let (key, family, score, count) = match lens {
                    Lens::Coverage => ("coverage-limits", Family::Coverage, 100, coverage),
                    Lens::Destinations => (
                        "send-records-by-host",
                        Family::Relationship,
                        90,
                        if named_host_count > 1 || self.unknown_host.count > 0 {
                            named_host_count
                        } else {
                            0
                        },
                    ),
                    Lens::Timeline => (
                        "source-records-by-age",
                        Family::Time,
                        80,
                        if self.occupied_bins() > 1 {
                            time_count
                        } else {
                            0
                        },
                    ),
                    Lens::Sources => (
                        "records-by-source",
                        Family::Distribution,
                        60,
                        if sources > 1 { self.total } else { 0 },
                    ),
                };
                Candidate::new(format!("vigil:studio:{scope}:{key}"), family, score, count)
            })
            .collect()
    }
}

pub(super) fn view(rows: &[&Observation], warnings_only: bool) -> El {
    let summary = Summary::from_rows(rows);
    let chosen = select(&summary.candidates(warnings_only), MAX_VIEWS);
    let mut discovery = stack()
        .key("watch-visual-discovery")
        .child(title("Visual discovery"))
        .child(note(format!(
            "{} retained {} in this filtered decision and gap view. These are not total activity counts.",
            summary.total,
            if summary.total == 1 { "record" } else { "records" }
        )));
    if chosen.is_empty() {
        return discovery.child(note(
            "No comparative visual or explicit coverage finding is supported. Review the retained observations below.",
        ));
    }
    for index in chosen {
        if let Some(lens) = LENSES.get(index) {
            discovery = discovery.child(match lens {
                Lens::Coverage => coverage(&summary),
                Lens::Destinations => destinations(&summary),
                Lens::Timeline => timeline(&summary),
                Lens::Sources => sources(&summary),
            });
        }
    }
    discovery
}

fn record_bar(count: usize, peak: usize) -> El {
    rune::row()
        .w_full()
        .h(7.0)
        .gap(0.0)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(hex("#263947"))
        .children((count > 0).then(|| {
            rune::el()
                .w(0.0)
                .grow(count as f32)
                .fill(hex("#63EDDB"))
        }))
        .children((peak > count).then(|| {
            rune::el().w(0.0).grow((peak - count) as f32)
        }))
        .a11y_hidden()
}

fn count_row(caption: &str, count: usize, peak: usize) -> El {
    stack()
        .gap(4.0)
        .child(
            row()
                .child(label(caption, TEXT_PRIMARY).w(0.0).grow(1.0))
                .child(note(count.to_string())),
        )
        .child(record_bar(count, peak))
}

fn sources(summary: &Summary) -> El {
    let peak = summary.counts.iter().copied().max().unwrap_or(1);
    let mut chart = panel()
        .key("watch-discovery-sources")
        .child(title("Retained records by source"))
        .child(note(
            "These categories count records, not bytes, distinct applications or detections.",
        ));
    for (caption, count) in SOURCES.into_iter().zip(summary.counts) {
        if count > 0 {
            chart = chart.child(count_row(caption, count, peak));
        }
    }
    chart
}

fn coverage(summary: &Summary) -> El {
    let mut card = panel()
        .key("watch-discovery-coverage")
        .child(title("Recorded coverage limits"))
        .child(note(
            "Recorded gaps are evidence of incomplete visibility. The absence of a gap record does not establish complete coverage.",
        ));
    if summary.gaps.count > 0 {
        card = card.child(
            row()
                .child(
                    label(format!("{} gap records", summary.gaps.count), STATUS_WARN)
                        .w(0.0)
                        .grow(1.0),
                )
                .child(observation_link(
                    "watch-discovery-gap",
                    &format!("Inspect #{}", summary.gaps.latest_id),
                    summary.gaps.latest_id,
                )),
        );
    }
    if summary.hosts.is_empty() && summary.unknown_host.count > 0 {
        card = card.child(
            row()
                .child(
                    label(
                        format!(
                            "{} registered send records have no destination",
                            summary.unknown_host.count
                        ),
                        TEXT_PRIMARY,
                    )
                    .w(0.0)
                    .grow(1.0),
                )
                .child(observation_link(
                    "watch-discovery-unknown",
                    &format!("Inspect #{}", summary.unknown_host.latest_id),
                    summary.unknown_host.latest_id,
                )),
        );
    }
    card
}

fn destinations(summary: &Summary) -> El {
    let mut groups: Vec<_> = summary.hosts.iter().collect();
    groups.sort_by(|(left, a), (right, b)| b.count.cmp(&a.count).then_with(|| left.cmp(right)));
    let omitted: usize = groups
        .iter()
        .skip(MAX_HOSTS)
        .map(|(_, group)| group.count)
        .sum();
    let peak = groups
        .first()
        .map_or(1, |(_, group)| group.count)
        .max(summary.unknown_host.count)
        .max(omitted);
    let mut chart = panel()
        .key("watch-discovery-destinations")
        .child(title("Registered send records by destination"))
        .child(note(format!(
            "{} retained send records. Transfer outcomes are unknown; interface traffic is not attributed to these destinations.",
            summary.counts[3]
        )));
    for (host, group) in groups.into_iter().take(MAX_HOSTS) {
        chart = chart.child(
            count_row(host, group.count, peak).child(
                observation_link(
                    &format!("watch-discovery-host-{host}"),
                    &format!("Inspect #{}", group.latest_id),
                    group.latest_id,
                )
                .self_start(),
            ),
        );
    }
    if omitted > 0 {
        chart = chart.child(count_row("Other recorded destinations", omitted, peak));
    }
    if summary.unknown_host.count > 0 {
        chart = chart.child(
            count_row("Destination unavailable", summary.unknown_host.count, peak).child(
                observation_link(
                    "watch-discovery-unknown",
                    &format!("Inspect #{}", summary.unknown_host.latest_id),
                    summary.unknown_host.latest_id,
                )
                .self_start(),
            ),
        );
    }
    chart
}

fn timeline(summary: &Summary) -> El {
    let mut chart = panel()
        .key("watch-discovery-timeline")
        .child(title("Retained source activity by time"));
    if let Some(last) = summary.last_ms {
        chart = chart.child(note(format!(
            "Age in minutes before {} · latest retained hour. A dash means no retained record in that bin, not zero underlying activity.",
            stamp(last)
        )));
    }
    let ages = ["50–60", "40–50", "30–40", "20–30", "10–20", "0–10"];
    chart = chart.child(
        rune::row()
            .w_full()
            .gap(4.0)
            .child(note("Age (min)").w(116.0))
            .children(ages.map(|age| {
                rune::col()
                    .w(0.0)
                    .min_w(0.0)
                    .grow(1.0)
                    .center()
                    .child(note(age).font(TextStyle::new(11.0, 500.0)))
            })),
    );
    let peak = summary.time.iter().flatten().copied().max().unwrap_or(1);
    for (caption, counts) in SOURCES.into_iter().zip(summary.time) {
        if counts.iter().all(|count| *count == 0) {
            continue;
        }
        chart = chart.child(
            rune::row()
                .w_full()
                .gap(4.0)
                .center_y()
                .child(label(caption, TEXT_SECONDARY).w(116.0))
                .children(counts.into_iter().enumerate().map(|(bin, count)| {
                    let fill = if count == 0 {
                        "#20313D"
                    } else if count as f32 / peak as f32 >= 0.5 {
                        "#236B67"
                    } else {
                        "#254548"
                    };
                    rune::col()
                        .w(0.0)
                        .min_w(0.0)
                        .grow(1.0)
                        .min_h(30.0)
                        .center()
                        .fill(hex(fill))
                        .radius(4.0)
                        .description(format!(
                            "{caption}, {} minutes old: {}",
                            ages[bin],
                            if count == 0 {
                                "no retained records".to_owned()
                            } else {
                                format!("{count} retained records")
                            }
                        ))
                        .child(label(
                            if count == 0 {
                                "—".to_owned()
                            } else {
                                count.to_string()
                            },
                            TEXT_PRIMARY,
                        ))
                })),
        );
    }
    chart
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: u64, at_ms: u64, kind: Kind, host: Option<&str>) -> Observation {
        Observation {
            id,
            at_ms,
            kind,
            host: host.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn summarizes_retained_counts_without_attributing_interfaces_or_empty_hosts() {
        let records = [
            record(1, 30 * BIN_MS, Kind::Interface, Some("not-attributed.invalid")),
            record(2, 30 * BIN_MS, Kind::File, Some("not-attributed.invalid")),
            record(3, 29 * BIN_MS, Kind::Request, Some("dest.invalid")),
            record(4, 30 * BIN_MS, Kind::Request, Some("dest.invalid")),
            record(5, 30 * BIN_MS, Kind::Request, Some("")),
            record(6, 20 * BIN_MS, Kind::Gap, None),
        ];
        let summary = Summary::from_rows(&records.iter().collect::<Vec<_>>());
        assert_eq!(summary.total, 6);
        assert_eq!(summary.counts, [1, 1, 0, 3, 0, 1]);
        assert_eq!(summary.hosts.len(), 1);
        assert_eq!(summary.hosts["dest.invalid"].count, 2);
        assert_eq!(summary.hosts["dest.invalid"].latest_id, 4);
        assert_eq!(summary.unknown_host.count, 1);
        assert_eq!(summary.gaps.latest_id, 6);
        assert_eq!(summary.time[3], [0, 0, 0, 0, 1, 2]);
        assert_eq!(summary.time[GAP], [0; BINS]); // outside retained hour
        assert_eq!(summary.occupied_bins(), 2);
    }

    #[test]
    fn omits_unsupported_views() {
        let single = record(1, BIN_MS, Kind::File, None);
        let summary = Summary::from_rows(&[&single]);
        assert!(select(&summary.candidates(false), MAX_VIEWS).is_empty());
        let unknown = record(2, 2 * BIN_MS, Kind::Request, None);
        let summary = Summary::from_rows(&[&unknown]);
        let selected = select(&summary.candidates(true), MAX_VIEWS);
        assert_eq!(selected, vec![0]); // explicit missing destination coverage only
    }
}
