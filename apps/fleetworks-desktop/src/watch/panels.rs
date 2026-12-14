use std::collections::BTreeMap;

use chrono::DateTime;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use rune::El;

use super::presentation::access_label;
use super::presentation::row;
use super::presentation::stack;
use super::presentation::View;
use super::Confirmation;
use super::Screen;
use crate::analysis_views::visuals;
use crate::app::State;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components::status_pill;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

fn time(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .map_or_else(
            || "Unknown time".into(),
            |date| date.format("%b %d %H:%M:%S UTC").to_string(),
        )
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} B"),
        1000..=999_999 => format!("{:.1} KB", bytes as f64 / 1000.0),
        _ => format!("{:.2} MB", bytes as f64 / 1_000_000.0),
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::File => "File",
        Kind::Removed => "Removed",
        Kind::Interface => "Interface",
        Kind::Socket => "Socket",
        Kind::Request => "Request",
        Kind::Lookup => "Lookup",
        Kind::Gap => "Coverage gap",
    }
}

fn display_detail(record: &Observation) -> String {
    match record.kind {
        Kind::Interface => format!(
            "{} sent · {} received · {:.1}s sampled",
            size(record.sent),
            size(record.received),
            record.duration_ms as f64 / 1000.0
        ),
        Kind::File => format!("{} · {}", size(record.count), record.detail),
        _ => record.detail.clone(),
    }
}

fn observed_link(record: &Observation, other: &Observation) -> GraphEdgeKind {
    if record
        .sha256
        .as_ref()
        .is_some_and(|digest| other.sha256.as_ref() == Some(digest))
        || record
            .host
            .as_ref()
            .is_some_and(|host| other.host.as_ref() == Some(host))
        || record
            .ip
            .as_ref()
            .is_some_and(|ip| other.ip.as_ref() == Some(ip))
    {
        GraphEdgeKind::SharedAttribute
    } else {
        GraphEdgeKind::Candidate
    }
}

impl View<'_> {
    fn badge(&self, record: &Observation) -> El {
        let (status, tone) = if record.reviewed {
            ("Reviewed", StatusTone::Neutral)
        } else if record.warning.is_some() {
            ("Needs review", StatusTone::Warn)
        } else {
            (kind_label(record.kind), StatusTone::Cyan)
        };
        status_pill(status, None, tone, self.kit)
    }

    fn record_row(&self, record: &Observation, target: Screen) -> El {
        let id = record.id;
        let summary = record
            .warning
            .clone()
            .unwrap_or_else(|| display_detail(record));
        let action = match target {
            Screen::Tools => "Use",
            Screen::Replay => "Replay",
            _ => "Investigate",
        };
        stack()
            .key(format!("watch-record-{id}"))
            .padding(10.0)
            .radius(8.0)
            .fill(self.kit.c.bg_deep)
            .child(
                row()
                    .child(self.badge(record))
                    .child(quiet(format!("#{id} · {}", time(record.at_ms)), self.kit))
                    .child(rune::col().grow(1.0))
                    .child(self.link(format!("watch-inspect-{id}"), action, target, Some(id))),
            )
            .child(heading(&record.subject, self.kit).wrap_anywhere())
            .child(quiet(summary, self.kit).wrap_anywhere())
    }

    fn paginate(&self, mut body: El, length: usize, page_size: usize) -> (El, usize) {
        let start = self
            .state
            .watch
            .offset
            .min(length.saturating_sub(1) / page_size * page_size);
        if length > page_size {
            let page = |label: &str, offset: usize, disabled: bool| {
                self.button(
                    ActionButton::new(label)
                        .key(format!("watch-page-{label}"))
                        .disabled(disabled)
                        .on_press(move |state: &mut State| state.watch.offset = offset),
                )
            };
            body = body.child(
                row()
                    .child(page("Newer", start.saturating_sub(page_size), start == 0))
                    .child(quiet(
                        format!(
                            "{}–{} of {}",
                            start + 1,
                            (start + page_size).min(length),
                            length
                        ),
                        self.kit,
                    ))
                    .child(page(
                        "Older",
                        start + page_size,
                        start + page_size >= length,
                    )),
            );
        }
        (body, start)
    }

    fn records(&self, title: &str, records: &[&Observation], target: Screen) -> El {
        const PAGE: usize = 6;
        let body = stack().child(heading(format!("{title}  ·  {}", records.len()), self.kit));
        if records.is_empty() {
            return body.child(quiet(
                "No matching observations in this snapshot.",
                self.kit,
            ));
        }
        let (body, start) = self.paginate(body, records.len(), PAGE);
        body.children(
            records
                .iter()
                .skip(start)
                .take(PAGE)
                .map(|record| self.record_row(record, target)),
        )
    }

    pub(super) fn monitor(&self) -> El {
        let all = &self.snapshot.observations;
        let kit = self.kit;
        let records: Vec<_> = all
            .iter()
            .rev()
            .filter(|r| match self.screen {
                Screen::Files => matches!(r.kind, Kind::File | Kind::Removed | Kind::Lookup),
                Screen::Network => matches!(
                    r.kind,
                    Kind::Interface | Kind::Socket | Kind::Request | Kind::Gap
                ),
                _ => r.warning.is_some(),
            })
            .collect();
        let title = match self.screen {
            Screen::Files => "Scoped file history",
            Screen::Network => "Network observations",
            _ => "Warnings",
        };
        let mut left = stack();
        let mut right = stack();
        if self.screen == Screen::Network {
            let latest = all.iter().rev().find(|r| r.kind == Kind::Interface);
            if let Some(latest) = latest {
                let marks = all
                    .iter()
                    .rev()
                    .filter(|r| r.kind == Kind::Interface && r.subject == latest.subject)
                    .take(6)
                    .map(|r| {
                        ChartMark::new(
                            format!("#{} · {}s", r.id, r.duration_ms / 1000),
                            r.sent.into(),
                        )
                    })
                    .collect::<Vec<_>>();
                let data = ChartData::new(
                    ChartKind::Bars,
                    "Bytes sent per observed interval · newest first",
                    marks,
                );
                left = left
                    .child(heading(&latest.subject, kit).wrap_anywhere())
                    .child(line(display_detail(latest), kit))
                    .children(visuals::chart(
                        &data,
                        0,
                        self.plot_width(),
                        None,
                        false,
                        kit,
                    ));
            }
            right=right.child(heading("Device coverage",kit))
                .child(line("Interface counters include other apps. Socket samples and Fleetworks requests are separate observations.",kit))
                .child(quiet("No packet contents. Attribution varies by platform and permissions.",kit))
                .child(self.link("watch-history","Hourly patterns",Screen::Studio,None));
        } else {
            let open = all
                .iter()
                .filter(|r| r.warning.is_some() && !r.reviewed)
                .count();
            let files = all.iter().filter(|r| r.kind == Kind::File).count();
            let gaps = all.iter().filter(|r| r.kind == Kind::Gap).count();
            left = left.child(
                row()
                    .child(status_pill(
                        format!("{open} open"),
                        None,
                        if open == 0 {
                            StatusTone::Neutral
                        } else {
                            StatusTone::Warn
                        },
                        kit,
                    ))
                    .child(status_pill(
                        format!("{files} file records"),
                        None,
                        StatusTone::Cyan,
                        kit,
                    ))
                    .child(status_pill(
                        format!("{gaps} gaps"),
                        None,
                        StatusTone::Neutral,
                        kit,
                    )),
            );
            right=right.child(heading("Collection scope",kit))
                .child(line("Files in this workstation’s folder and available network metadata across this device.",kit))
                .child(quiet(format!("{} retained records in this snapshot. A quiet interval can reflect missing coverage.",all.len()),kit));
        }
        right = right
            .child(heading("On-device model", kit))
            .child(quiet(&self.snapshot.model, kit).wrap_anywhere())
            .child(quiet(
                "Vigil selects local checks. A warning calls for review while activity continues.",
                kit,
            ))
            .child(self.link(
                "watch-view-replay",
                "Review decisions",
                Screen::Replay,
                None,
            ));
        left = left.child(self.records(title, &records, Screen::Investigation));
        self.columns(self.panel(left), self.panel(right))
    }

    fn evidence(&self, record: &Observation) -> El {
        let kit = self.kit;
        let mut body = stack()
            .child(row().child(self.badge(record)).child(quiet(
                format!(
                    "{} #{} · {}",
                    kind_label(record.kind),
                    record.id,
                    time(record.at_ms)
                ),
                kit,
            )))
            .child(heading(&record.subject, kit).wrap_anywhere())
            .children(record.warning.as_ref().map(|warning| {
                line(warning, kit)
                    .color(StatusTone::Warn.fg())
                    .wrap_anywhere()
            }))
            .child(line(display_detail(record), kit).wrap_anywhere());
        for (key, value) in [
            ("Host", &record.host),
            ("Address", &record.ip),
            ("Application", &record.app),
            ("SHA-256", &record.sha256),
        ] {
            if let Some(value) = value {
                body = body
                    .child(quiet(key, kit))
                    .child(line(value, kit).wrap_anywhere());
            }
        }
        body
    }

    fn related<'b>(&'b self, record: &Observation) -> Vec<&'b Observation> {
        record
            .decision
            .iter()
            .flat_map(|decision| decision.related.iter())
            .filter(|&&id| id < record.id)
            .filter_map(|&id| self.state.watch.record(id))
            .take(5)
            .collect()
    }

    fn graph(&self, record: &Observation, related: &[&Observation]) -> El {
        let kit = self.kit;
        let mut body = stack()
            .child(heading(format!("Threat Graph  ·  #{}", record.id), kit))
            .child(line(&record.subject, kit).wrap_anywhere());
        let mut nodes = vec![GraphNode::new(
            "root".into(),
            format!("{} #{}", kind_label(record.kind), record.id),
        )];
        let mut edges = Vec::new();
        let mut edge = |id: String, label: String, kind: GraphEdgeKind| {
            edges.push(GraphEdge::new("root".into(), id.clone(), kind));
            nodes.push(GraphNode::new(id, label));
        };
        for (key, value) in [
            ("Host", &record.host),
            ("IP", &record.ip),
            ("App", &record.app),
            ("SHA-256", &record.sha256),
        ] {
            if let Some(value) = value {
                edge(
                    key.into(),
                    format!("{key} · {}", value.chars().take(22).collect::<String>()),
                    GraphEdgeKind::Recorded,
                );
            }
        }
        for other in related {
            edge(
                other.id.to_string(),
                format!("{} #{}", kind_label(other.kind), other.id),
                observed_link(record, other),
            );
        }
        if let Some(graph) =
            visuals::relationship_graph(&nodes, &edges, 1, self.plot_width(), None, false, kit)
        {
            body = body.child(graph);
        } else if edges.is_empty() {
            body = body.child(quiet(
                "No retained relationships for this observation.",
                kit,
            ));
        } else {
            body = body.children(
                nodes
                    .iter()
                    .skip(1)
                    .map(|node| line(&node.label, kit).wrap_anywhere()),
            );
        }
        body.child(quiet("Recorded fields belong to this observation. Other records may share a host, address or hash, or be candidates for comparison. Links do not establish causation.",kit))
    }

    fn decision(&self, record: &Observation) -> El {
        let kit = self.kit;
        let Some(d) = &record.decision else {
            return quiet("No recorded tool decision.", kit);
        };
        let ranked = d
            .ranked
            .iter()
            .map(Action::label)
            .collect::<Vec<_>>()
            .join("  /  ");
        stack()
            .child(heading("Selected check", kit))
            .child(status_pill(
                d.selected.label(),
                None,
                StatusTone::Accent,
                kit,
            ))
            .child(line(&d.result, kit).wrap_anywhere())
            .child(quiet(&d.model, kit).wrap_anywhere())
            .child(heading("Ranked choices", kit))
            .child(quiet(ranked, kit))
    }

    fn checks(&self, record: &Observation) -> El {
        let id = record.id;
        let mut body = stack().child(heading("Run a local check", self.kit)).child(
            row().children(
                record
                    .eligible()
                    .into_iter()
                    .filter(|&action| action != Action::Wait)
                    .map(|action| {
                        self.command(
                            format!("watch-run-{action:?}"),
                            action.label(),
                            Command::Run { id, action },
                        )
                    }),
            ),
        );
        if let (Kind::File, Some(sha256)) = (record.kind, &record.sha256) {
            body = body.child(if self.snapshot.access == Access::Review {
                self.review(
                    "watch-lookup",
                    "Preview CIRCL lookup",
                    Confirmation::Lookup {
                        id,
                        sha256: sha256.clone(),
                    },
                )
            } else {
                quiet(
                    "To review this digest with CIRCL, allow reviewed lookups in Vigil settings.",
                    self.kit,
                )
            });
        }
        body
    }

    pub(super) fn investigation(&self) -> El {
        let Some(record) = self
            .state
            .watch
            .selected
            .and_then(|id| self.state.watch.record(id))
        else {
            return quiet(
                "This record is no longer in the snapshot. Return to the list to choose another.",
                self.kit,
            );
        };
        let related = self.related(record);
        let mut left = if self.screen == Screen::Graph {
            self.graph(record, &related)
        } else {
            self.evidence(record)
        };
        if record.warning.is_some() {
            left = left.child(self.command(
                "watch-review",
                if record.reviewed {
                    "Reopen warning"
                } else {
                    "Mark reviewed"
                },
                Command::Review {
                    id: record.id,
                    reviewed: !record.reviewed,
                },
            ));
        }
        if !related.is_empty() {
            left = left.child(heading("Earlier evidence", self.kit)).children(
                related
                    .iter()
                    .map(|r| self.record_row(r, Screen::Investigation)),
            );
        }
        let mut right = stack().child(self.decision(record));
        if record.eligible().len() > 1 {
            right = right.child(self.checks(record));
        }
        self.columns(self.panel(left), self.panel(right))
    }

    pub(super) fn decisions(&self) -> El {
        let replay = self.screen == Screen::Replay;
        let kit = self.kit;
        let records: Vec<_> = self
            .snapshot
            .observations
            .iter()
            .rev()
            .filter(|r| {
                if replay {
                    r.decision.is_some()
                } else {
                    r.eligible().len() > 1
                }
            })
            .collect();
        let selected = match self.state.watch.selected {
            Some(id) => self.state.watch.record(id),
            None => records.first().copied(),
        };
        let mut left = stack()
            .child(heading(
                if replay {
                    "Decision replay"
                } else {
                    "Local checks"
                },
                kit,
            ))
            .child(quiet(
                if replay {
                    "Inspect the saved choices and result at the time of each observation."
                } else {
                    "Choose a record to inspect using only retained workstation data."
                },
                kit,
            ));
        if let Some(record) = selected {
            left = left.child(self.evidence(record));
            if replay {
                left = left.child(self.decision(record));
                let ids = self
                    .related(record)
                    .iter()
                    .map(|r| format!("#{}", r.id))
                    .collect::<Vec<_>>();
                if !ids.is_empty() {
                    left = left.child(line(
                        format!("Earlier evidence  ·  {}", ids.join(", ")),
                        kit,
                    ));
                }
            } else if record.eligible().len() > 1 {
                left = left.child(self.checks(record));
            } else {
                left = left.child(quiet("No local check applies to this record.", kit));
            }
            left = left.child(self.link(
                "watch-focus",
                "Open investigation",
                Screen::Investigation,
                Some(record.id),
            ));
        } else {
            left = left.child(quiet("Choose an available observation to continue.", kit));
        }
        self.columns(
            self.panel(left),
            self.panel(self.records(
                if replay {
                    "Saved decisions"
                } else {
                    "Available records"
                },
                &records,
                self.screen,
            )),
        )
    }

    pub(super) fn studio(&self) -> El {
        let kit = self.kit;
        let hours = &self.snapshot.hours;
        let focus = self
            .state
            .watch
            .interface
            .as_deref()
            .or_else(|| hours.last().map(|h| h.subject.as_str()));
        let mut left = stack().child(heading("Traffic by hour", kit)).child(quiet(
            "UTC · sampled hours for one network interface. Gaps are unobserved time.",
            kit,
        ));
        if let Some(subject) = focus {
            let mut subjects = Vec::new();
            for hour in hours.iter().rev() {
                if !subjects.contains(&hour.subject) {
                    subjects.push(hour.subject.clone());
                }
            }
            if subjects.len() > 1 {
                left = left.child(row().children(subjects.into_iter().enumerate().map(
                    |(index, name)| {
                        self.button(
                            ActionButton::new(&name)
                                .key(format!("watch-interface-{index}"))
                                .finish(if name == subject {
                                    MetalFinish::GoldCta
                                } else {
                                    MetalFinish::Gunmetal
                                })
                                .on_press(move |s: &mut State| {
                                    s.watch.offset = 0;
                                    s.watch.interface = Some(name.clone())
                                }),
                        )
                    },
                )));
            }
            let history: Vec<_> = hours
                .iter()
                .rev()
                .filter(|h| h.subject == subject)
                .collect();
            let (body, start) = self.paginate(left, history.len(), 8);
            left = body;
            let samples = &history[start..(start + 8).min(history.len())];
            let marks = samples
                .iter()
                .rev()
                .map(|hour| {
                    let label = time(hour.start_ms);
                    let mut mark =
                        ChartMark::new(label.get(..12).unwrap_or(&label), hour.sent.into());
                    mark.comparison = Some(hour.received.into());
                    mark
                })
                .collect();
            let mut data = ChartData::new(ChartKind::Paired, "Measured bytes", marks);
            data.comparison_labels = Some(["Sent".into(), "Received".into()]);
            left = left
                .child(heading(subject, kit).wrap_anywhere())
                .children(visuals::chart(
                    &data,
                    0,
                    self.plot_width(),
                    None,
                    false,
                    kit,
                ));
            for hour in samples {
                left = left
                    .child(line(
                        format!(
                            "{}  ·  {} out  ·  {} in",
                            time(hour.start_ms),
                            size(hour.sent),
                            size(hour.received)
                        ),
                        kit,
                    ))
                    .child(quiet(
                        format!(
                            "{} samples  ·  {:.1} s measured",
                            hour.samples,
                            hour.duration_ms as f64 / 1000.0
                        ),
                        kit,
                    ));
            }
        } else {
            left = left.child(quiet("Waiting for the first measured interval.", kit));
        }
        let mut hosts = BTreeMap::new();
        let mut digests = BTreeMap::new();
        let mut choices = BTreeMap::new();
        for record in &self.snapshot.observations {
            if let Some(host) = &record.host {
                *hosts.entry(host.as_str()).or_insert(0usize) += 1;
            }
            if record.kind == Kind::File {
                if let Some(hash) = &record.sha256 {
                    *digests.entry(hash).or_insert(0usize) += 1;
                }
            }
            if let Some(decision) = &record.decision {
                *choices.entry(decision.selected.label()).or_insert(0usize) += 1;
            }
        }
        let mut frequent: Vec<_> = hosts.into_iter().filter(|(_, count)| *count >= 2).collect();
        frequent.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let mut right = stack()
            .child(heading("Recurring signals", kit))
            .child(quiet(
                format!(
                    "Across {} retained records",
                    self.snapshot.observations.len()
                ),
                kit,
            ))
            .child(line(
                format!(
                    "{} recurring hosts · {} repeated file digests",
                    frequent.len(),
                    digests.values().filter(|&&count| count > 1).count()
                ),
                kit,
            ));
        for (host, count) in frequent.into_iter().take(5) {
            right = right.child(quiet(format!("{host}  ·  {count} records"), kit).wrap_anywhere());
        }
        right = right
            .child(heading("Selected checks", kit))
            .children(
                choices
                    .into_iter()
                    .map(|(label, count)| line(format!("{label}  ·  {count}"), kit)),
            )
            .child(self.link("watch-studio-files", "Inspect files", Screen::Files, None));
        self.columns(self.panel(left), self.panel(right))
    }

    pub(super) fn settings(&self) -> El {
        let kit = self.kit;
        let current = self.snapshot.access;
        let mut left=stack().child(heading("Internet access",kit))
            .child(quiet("Embedded starts offline. Choose what to allow in this session. Each download and lookup requires confirmation.",kit));
        for (access,text) in [
            (Access::Offline,"Run only on-device checks. No provider requests."),
            (Access::Updates,"Allow manual updates of The Spamhaus Project’s IP ranges. Compare destinations locally."),
            (Access::Review,"Also allow individual file digest lookups with CIRCL after previewing the full SHA-256."),
        ] {
            left=left.child(self.button(ActionButton::new(access_label(access)).key(format!("watch-access-{access:?}"))
                .disabled(self.locked())
                .finish(if current==access {MetalFinish::GoldCta}else{MetalFinish::Gunmetal})
                .on_press(move|s:&mut State|s.watch_command(Command::Configure{access}))))
                .child(line(text,kit));
        }
        let mut right = stack()
            .child(heading("Public range list", kit))
            .child(line(&self.snapshot.feed, kit).wrap_anywhere())
            .child(quiet("The Spamhaus Project · daily download limit", kit));
        if current != Access::Offline {
            right =
                right.child(self.review("watch-refresh", "Review download", Confirmation::Refresh));
        }
        if current == Access::Review {
            right =
                right.child(self.link("watch-check-file", "Choose a file", Screen::Files, None));
        }
        right = right.child(heading("Local monitoring", kit)).child(quiet(
            "Stop ends collection. Recorded observations stay available for review.",
            kit,
        ));
        self.columns(self.panel(left), self.panel(right))
    }
}
