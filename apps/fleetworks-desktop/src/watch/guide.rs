//! Present only the loaded workstation snapshot. No new probes or lookups.
use super::panels::{size, time};
use super::presentation::View;
use super::Screen;
use crate::guided::review::{Item, Review, Surface};
use fleetworks_contracts::watch::Kind;
use rune::El;

impl View<'_> {
    pub(super) fn guided_review(&self) -> Option<El> {
        let watch = &self.state.watch;
        let mut items = Vec::new();
        let records = &self.snapshot.observations;
        let mut ids = Vec::new();
        let mut times = Vec::new();
        let mut root = String::new();
        let (stage, lens, question, unit, method, caveat) = match self.screen {
            Screen::Graph | Screen::Investigation => {
                let r = watch.record(watch.graph_origin.or(watch.selected)?)?;
                root = format!("{} #{}", super::panels::kind_label(r.kind), r.id);
                for (name, value) in [
                    ("Host", &r.host),
                    ("Address", &r.ip),
                    ("Application", &r.app),
                    ("SHA-256", &r.sha256),
                ] {
                    let Some(value) = value.as_ref().filter(|v| !v.is_empty()) else {
                        continue;
                    };
                    items.push(Item {
                        id: name.into(),
                        name: name.into(),
                        value: 0.0,
                        display: value.clone(),
                        note: "Recorded context".into(),
                        source: format!(
                            "{root} · {} · {} · {name} · {value}",
                            time(r.at_ms),
                            r.subject
                        ),
                    });
                }
                (
                    2,
                    "Threat graph",
                    "What connects this observation to local activity?",
                    "Recorded context",
                    "Read the attributes saved with this observation.",
                    "A shared attribute cannot establish causation or prove a transfer.",
                )
            }
            Screen::Studio | Screen::Network => {
                let hours = &self.snapshot.hours;
                let interface = watch
                    .interface
                    .as_deref()
                    .or_else(|| hours.last().map(|h| h.subject.as_str()))?;
                for h in hours
                    .iter()
                    .rev()
                    .filter(|h| h.subject == interface)
                    .take(6)
                {
                    times.push(h.start_ms);
                    items.push(Item {
                        id: format!("{}-{}", h.subject, h.start_ms),
                        name: i64::try_from(h.start_ms)
                            .ok()
                            .and_then(chrono::DateTime::from_timestamp_millis)
                            .map_or_else(
                                || "Unknown time".into(),
                                |t| {
                                    t.with_timezone(&chrono::Local)
                                        .format("%b %-d · %-I %p")
                                        .to_string()
                                },
                            ),
                        value: h.received as f64,
                        display: size(h.received),
                        note: format!("Received on {}", h.subject),
                        source: format!(
                            "{} · {} · {} samples · {} received · {} sent",
                            time(h.start_ms),
                            h.subject,
                            h.samples,
                            size(h.received),
                            size(h.sent)
                        ),
                    });
                }
                items.reverse();
                times.reverse();
                (1,"Network patterns","When did the interface receive the most traffic?","Received traffic","Compare received bytes across sampled hours on the same interface.","Missing hours are unobserved. Interface totals cannot identify the application responsible.")
            }
            Screen::Files | Screen::Warnings | Screen::Replay => {
                let replay = self.screen == Screen::Replay;
                let files = self.screen == Screen::Files;
                for record in records.iter().rev() {
                    let name = if replay {
                        let Some(d) = &record.decision else {
                            continue;
                        };
                        d.selected.label().to_owned()
                    } else if files {
                        if !matches!(record.kind, Kind::File | Kind::Removed) {
                            continue;
                        }
                        record.subject.clone()
                    } else {
                        if record.warning.is_none() {
                            continue;
                        }
                        record.subject.clone()
                    };
                    if let Some(item) = items.iter_mut().find(|r| r.name == name) {
                        item.value += 1.0;
                        item.display = format!("{:.0}", item.value);
                    } else if items.len() < 8 {
                        items.push(Item {
                            id: name.clone(),
                            name,
                            value: 1.0,
                            display: "1".into(),
                            note: format!("Latest · {}", time(record.at_ms)),
                            source: format!(
                                "Latest record #{} · {} · {} · {}",
                                record.id,
                                record.subject,
                                time(record.at_ms),
                                record
                                    .warning
                                    .as_deref()
                                    .unwrap_or_else(|| super::panels::kind_label(record.kind))
                            ),
                        });
                        ids.push(record.id);
                    }
                }
                if replay {
                    (
                        3,
                        "Decision replay",
                        "Which checks did Vigil select?",
                        "Recorded decisions",
                        "Count each selected check in the loaded observations.",
                        "A selected check is an investigation step. It cannot confirm a threat.",
                    )
                } else if files {
                    (
                        1,
                        "File history",
                        "Which files changed in the watched folder?",
                        "File events",
                        "Count recorded changes and removals by path in the loaded observations.",
                        "A file may have changed again since its last observation.",
                    )
                } else {
                    (0,"Current warnings","Which subjects have recorded warnings?","Warning records","Count warnings by subject, including reviewed records in this snapshot.","Several warnings can describe the same activity. Inspect the latest record before acting.")
                }
            }
            _ => return None,
        };
        if items.is_empty() {
            return None;
        }
        if !watch.guide.open {
            return Some(Surface::Vigil.enter(self.kit));
        }
        let review = Review {
            surface: Surface::Vigil,
            selection: &watch.guide,
            title: match self.screen {
                Screen::Files => "Vigil · Files",
                Screen::Warnings => "Vigil · Current",
                Screen::Graph | Screen::Investigation => "Vigil · Investigation",
                _ => "Vigil Studio",
            },
            lens,
            stage,
            question,
            instruction: if !root.is_empty() {
                "Select an attribute to inspect the recorded relationship."
            } else if !times.is_empty() {
                "Select a sampled hour to inspect its received traffic."
            } else {
                "Select an item to inspect its evidence. Up to eight recent groups are shown."
            },
            unit,
            method,
            caveat,
            rows: &items,
        };
        let id = ids.get(review.index()).copied();
        let next = Surface::Vigil.advance(
            "review-continue",
            if id.is_some() {
                "Investigate   →"
            } else {
                "Decision replay   →"
            },
            self.kit,
            move |s, tx| {
                s.watch.guide = Default::default();
                s.open_watch(
                    if id.is_some() {
                        Screen::Investigation
                    } else {
                        Screen::Replay
                    },
                    id,
                    "review-open",
                    tx,
                );
                if s.watch.selected == id
                    && matches!(s.watch.screen, Some(Screen::Investigation | Screen::Replay))
                {
                    s.watch.guide.open = true;
                }
            },
        );
        let width = (self.width - 4.0).min(1138.0);
        let plot = width - if width < 800.0 { 45.0 } else { 85.0 };
        let visual = if !root.is_empty() {
            Some(super::guide_charts::graph(&review, &root, plot, self.kit))
        } else if !times.is_empty() && plot >= times.len() as f32 * 38.0 {
            Some(super::guide_charts::traffic(
                &review, &times, plot, self.kit,
            ))
        } else {
            None
        };
        Some(review.page(self.width, self.kit, visual, Some(next)))
    }
}
