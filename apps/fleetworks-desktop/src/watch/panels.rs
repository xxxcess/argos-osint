use std::collections::BTreeMap;
use std::rc::Rc;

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
use super::InspectorTarget;
use super::Screen;
use crate::analysis_views::visuals;
use crate::app::State;
use crate::material::MetalFinish;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components::status_pill;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

pub(super) fn time(ms: u64) -> String {
    i64::try_from(ms).map_or_else(|_| "Unknown time".into(), crate::guided::local_time)
}

pub(super) fn size(bytes: u64) -> String {
    crate::guided::size(bytes)
}

// Keep one scale across a chart so each mark remains comparable.
fn traffic_scale(peak: u64) -> (&'static str, f64) {
    match peak {
        0..=999 => ("B", 1.0),
        1000..=999_999 => ("KB", 1_000.0),
        1_000_000..=999_999_999 => ("MB", 1_000_000.0),
        _ => ("GB", 1_000_000_000.0),
    }
}

pub(super) fn kind_label(kind: Kind) -> &'static str {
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

const TRAFFIC_SCOPE: &str = "Interface totals cannot be assigned to an app.";
const SOCKET_SCOPE: &str = if cfg!(target_os = "macos") {
    "Socket coverage unavailable on macOS."
} else if cfg!(target_os = "linux") {
    "Only visible established TCP connections for this user are sampled. Some may be missed."
} else {
    "Socket coverage unavailable on this platform."
};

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

fn request_job_id(record: &Observation) -> Option<&str> {
    if record.kind != Kind::Request {
        return None;
    }
    record.job_id.as_deref().or_else(|| {
        // Older retained request records included the job reference in the detail.
        record
            .detail
            .strip_prefix("HTTP attempt · ")?
            .strip_suffix(" · outcome unknown")
    })
}

fn nodes_for_fields(record: &Observation) -> usize {
    [&record.host, &record.ip, &record.app, &record.sha256]
        .into_iter()
        .filter(|value| value.as_ref().is_some_and(|value| !value.is_empty()))
        .count()
}

fn observed_link(record: &Observation, other: &Observation) -> GraphEdgeKind {
    let shared = [
        (&record.sha256, &other.sha256),
        (&record.host, &other.host),
        (&record.ip, &other.ip),
    ]
    .into_iter()
    .any(|(left, right)| left.as_ref().is_some_and(|value| !value.is_empty()) && left == right);
    if shared {
        GraphEdgeKind::SharedAttribute
    } else {
        GraphEdgeKind::Candidate
    }
}

impl View<'_> {
    fn evidence_age(&self, record: &Observation) -> &'static str {
        if !self.snapshot.enabled {
            return "Retained history";
        }
        match self.snapshot.session_after_id {
            Some(cutoff) if record.id <= cutoff => "Earlier session",
            Some(_) => "Latest recorded session",
            None => "Retained history",
        }
    }

    pub(super) fn badge(&self, record: &Observation) -> El {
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
        let inline = self.state.watch.workspace && target == Screen::Investigation;
        let action = if inline {
            "Inspect"
        } else {
            match target {
                Screen::Tools => "Use",
                Screen::Replay => "Replay",
                _ => "Investigate",
            }
        };
        let key = format!("watch-inspect-{id}");
        let replay = self.screen == Screen::Replay && target == Screen::Replay;
        let open =
            if replay {
                self.button(ActionButton::new(action).key(key).on_press_tx(
                    move |state: &mut State, tx| state.select_replay_record(id, true, tx),
                ))
            } else if inline {
                let opener = key.clone();
                self.button(ActionButton::new(action).key(key).on_press_tx(
                    move |state: &mut State, tx| {
                        state.select_vigil_observation(id, &opener, tx);
                    },
                ))
            } else {
                self.link(key, action, target, Some(id))
            };
        if replay || (inline && self.screen == Screen::Warnings) {
            let mut subject = stack()
                .gap(2.0)
                .child(heading(&record.subject, self.kit).wrap_anywhere());
            if replay {
                if let Some(d) = &record.decision {
                    subject = subject.child(quiet(d.selected.label(), self.kit));
                }
            }
            let stamp = quiet(format!("#{id} · {}", time(record.at_ms)), self.kit);
            let wide = self.width >= 680.0;
            if !wide {
                subject = subject.child(stamp.clone());
            }
            let mut entry = rune::row()
                .center_y()
                .w_full()
                .gap(10.0)
                .key(format!("watch-record-{id}"))
                .padding(8.0)
                .radius(8.0);
            if self.state.watch.selected == Some(id) {
                entry = entry.fill(self.kit.c.bg_deep);
            }
            if wide {
                entry = entry.child(rune::col().w(132.0).child(self.badge(record)));
            } else {
                subject = subject.child(self.badge(record));
            }
            return entry
                .child(rune::col().grow(1.0).min_w(0.0).child(subject))
                .children(wide.then_some(stamp))
                .child(open);
        }
        stack()
            .key(format!("watch-record-{id}"))
            .padding(10.0)
            .radius(8.0)
            .fill(self.kit.c.bg_deep)
            .border(
                if self.state.watch.selected == Some(id) {
                    2.0
                } else {
                    0.0
                },
                theme::hex("#24DCE3"),
            )
            .child(
                row()
                    .child(self.badge(record))
                    .child(quiet(format!("#{id} · {}", time(record.at_ms)), self.kit))
                    .child(rune::col().grow(1.0))
                    .child(open),
            )
            .child(heading(&record.subject, self.kit).wrap_anywhere())
            .children(
                (!inline || self.state.watch.selected == Some(id))
                    .then(|| quiet(summary, self.kit).wrap_anywhere()),
            )
            .children(
                record
                    .warning
                    .as_ref()
                    .map(|_| quiet(self.evidence_age(record), self.kit)),
            )
    }

    fn paginate(&self, mut body: El, length: usize, page_size: usize) -> (El, usize) {
        let replay = self.screen == Screen::Replay;
        let offset = if replay {
            self.state.watch.replay.offset
        } else {
            self.state.watch.offset
        };
        let start = offset.min(length.saturating_sub(1) / page_size * page_size);
        if length > page_size {
            let page = |label: &str, offset: usize, disabled: bool| {
                self.button(
                    ActionButton::new(label)
                        .key(format!("watch-page-{label}"))
                        .disabled(disabled)
                        .on_press_tx(move |state: &mut State, tx| {
                            if let Some(InspectorTarget::Interval { .. }) = state.watch.inspector {
                                state.close_vigil_inspector(tx);
                            }
                            if replay {
                                state.watch.replay.offset = offset;
                            } else {
                                state.watch.offset = offset;
                            }
                        }),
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

    pub(super) fn feed_rows(&self, filters: El, records: &[&Observation]) -> El {
        const PAGE: usize = 6;
        let target = if self.screen == Screen::Replay {
            Screen::Replay
        } else {
            Screen::Investigation
        };
        let (toolbar, start) = self.paginate(filters, records.len(), PAGE);
        let page = &records[start..(start + PAGE).min(records.len())];
        let pinned = self
            .state
            .watch
            .selected
            .filter(|id| !page.iter().any(|record| record.id == *id))
            .and_then(|id| records.iter().find(|record| record.id == id));
        toolbar.children(
            pinned
                .into_iter()
                .chain(page)
                .map(|record| self.record_row(record, target)),
        )
    }

    pub(super) fn records(&self, title: &str, records: &[&Observation], target: Screen) -> El {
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
        let mut records: Vec<_> = all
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
        if self.screen == Screen::Warnings {
            records.sort_by_key(|record| record.reviewed);
        }
        let title = match self.screen {
            Screen::Files => "Scoped file history",
            Screen::Network => "Network observations",
            _ => "Findings",
        };
        let mut left = stack();
        let mut right = stack();
        if self.screen == Screen::Network {
            let latest = all.iter().rev().find(|r| r.kind == Kind::Interface);
            if let Some(latest) = latest {
                let observations: Vec<_> = all
                    .iter()
                    .rev()
                    .filter(|r| r.kind == Kind::Interface && r.subject == latest.subject)
                    .take(6)
                    .collect();
                let peak = observations.iter().map(|r| r.sent).max().unwrap_or(0);
                let (unit, scale) = traffic_scale(peak);
                let marks = observations
                    .iter()
                    .map(|record| {
                        ChartMark::numeric(
                            format!("#{} · {}s", record.id, record.duration_ms / 1000),
                            record.sent as f64 / scale,
                        )
                        .expect("scaled u64 traffic is finite")
                    })
                    .collect();
                let ids: Vec<_> = observations.iter().map(|record| record.id).collect();
                let selected = ids
                    .iter()
                    .position(|id| Some(*id) == self.state.watch.selected);
                let data = ChartData::new(
                    ChartKind::Bars,
                    format!("{unit} sent per observed interval · newest first"),
                    marks,
                );
                left = left
                    .child(heading(&latest.subject, kit).wrap_anywhere())
                    .child(line(display_detail(latest), kit))
                    .children(visuals::chart_with_selection(
                        &data,
                        2,
                        self.plot_width(),
                        selected,
                        Rc::new(move |state, index, key, tx| {
                            if let Some(id) = ids.get(index) {
                                state.select_vigil_observation(*id, key, tx);
                            }
                        }),
                        kit,
                    ));
            }
            right = right
                .child(heading("Device coverage", kit))
                .child(line(TRAFFIC_SCOPE, kit))
                .child(quiet(SOCKET_SCOPE, kit))
                .child(quiet(
                    "Fleetworks requests are recorded separately. No packet contents.",
                    kit,
                ))
                .child(self.link("watch-history", "Hourly patterns", Screen::Studio, None));
        } else {
            let open = self.state.unreviewed_watch_warnings().count();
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
                        count_label(files as u64, "file record"),
                        None,
                        StatusTone::Cyan,
                        kit,
                    ))
                    .child(status_pill(
                        count_label(gaps as u64, "gap"),
                        None,
                        StatusTone::Neutral,
                        kit,
                    )),
            );
            right = right.child(self.coverage());
        }
        right = right.child(self.link(
            "watch-view-replay",
            "Review decisions",
            Screen::Replay,
            None,
        ));
        left = left.children(self.inspector()).child(self.records(
            title,
            &records,
            Screen::Investigation,
        ));
        stack()
            .child(self.panel(left))
            .child(crate::guided::evidence(right, kit))
    }

    fn coverage(&self) -> El {
        let kit = self.kit;
        let mut panel = stack()
            .child(heading("Coverage", kit))
            .child(quiet("Selected folder", kit))
            .child(line(
                self.state.local_backend.state_dir.as_ref().map_or_else(
                    || "Registered Embedded workspace".to_owned(),
                    |folder| folder.display().to_string(),
                ),
                kit,
            ).wrap_anywhere())
            .child(quiet("Incremental read-only file observations within this folder.", kit))
            .child(line("Network interface counters", kit))
            .child(quiet("Device totals can include other apps. Interfaces can overlap. Counters provide no attribution.", kit))
            .child(line("TCP connections", kit))
            .child(quiet(SOCKET_SCOPE, kit))
            .child(line("Registered tool sends", kit))
            .child(quiet("Records track scoped send attempts. Delivery outcomes are unknown.", kit));
        if let Some(gap) = self
            .snapshot
            .observations
            .iter()
            .rev()
            .find(|r| r.kind == Kind::Gap)
        {
            panel = panel
                .child(status_pill(
                    "Recorded coverage gap",
                    None,
                    StatusTone::Warn,
                    kit,
                ))
                .child(
                    quiet(
                        format!("{} · {} · {}", gap.subject, gap.detail, time(gap.at_ms)),
                        kit,
                    )
                    .wrap_anywhere(),
                );
        }
        panel.child(quiet("A quiet interval can reflect missing coverage.", kit))
    }

    pub(super) fn evidence(&self, record: &Observation) -> El {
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
                stack()
                    .child(heading("Local warning rule", kit))
                    .child(
                        line(warning, kit)
                            .color(StatusTone::Warn.fg())
                            .wrap_anywhere(),
                    )
                    .child(quiet(
                        format!(
                            "Warning recorded at {} · {}",
                            time(record.at_ms),
                            self.evidence_age(record)
                        ),
                        kit,
                    ))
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
        if record.host.is_some() || record.ip.is_some() {
            body = body.child(
                quiet(
                    "A new destination alone does not establish malicious activity.",
                    kit,
                )
                .wrap_anywhere(),
            );
        }
        if let Some(job_id) = request_job_id(record) {
            let id = record.id;
            let job_id = job_id.to_owned();
            body = body
                .child(quiet("Registered job", kit))
                .child(line(&job_id, kit).wrap_anywhere())
                .child(
                    self.button(
                        ActionButton::new("Open job")
                            .key("watch-open-job")
                            .on_press_tx(move |state: &mut State, tx| {
                                if state.watch_snapshot().is_some()
                                    && state.watch.record(id).and_then(request_job_id)
                                        == Some(job_id.as_str())
                                {
                                    state.watch.leave();
                                    state.open_job(&job_id);
                                    tx.focus("jobs-back-to-list", tx.focus_visible());
                                }
                            }),
                    ),
                );
        }
        body
    }

    fn request_history(&self, record: &Observation) -> Option<El> {
        const MAX_SHOWN: usize = 12;
        if record.kind != Kind::Request {
            return None;
        }
        let host = record.host.as_deref()?;
        let attempts: Vec<_> = self
            .snapshot
            .observations
            .iter()
            .rev()
            .filter(|attempt| {
                attempt.kind == Kind::Request
                    && attempt.id <= record.id
                    && attempt.host.as_deref() == Some(host)
                    && record
                        .at_ms
                        .checked_sub(attempt.at_ms)
                        .is_some_and(|age| age <= 60_000)
            })
            .collect();
        let kit = self.kit;
        let marks = attempts
            .iter()
            .take(MAX_SHOWN)
            .filter_map(|attempt| {
                let ms_before = i64::try_from(record.at_ms.checked_sub(attempt.at_ms)?).ok()?;
                let mut mark =
                    ChartMark::new(format!("{:.1}s", -ms_before as f64 / 1_000.0), 1.into());
                mark.position = Some(-ms_before);
                Some(mark)
            })
            .collect();
        let chart = ChartData::new(
            ChartKind::Points,
            "Recorded sends by time before this observation",
            marks,
        );
        let shown = attempts.len().min(MAX_SHOWN);
        Some(stack()
            .key("watch-send-attempts")
            .child(heading("Recorded send attempts", kit))
            .child(quiet(format!("{shown} of {} retained attempts to {host} in the preceding minute. Outcomes are unknown.", attempts.len()), kit).wrap_anywhere())
            .children(visuals::chart(&chart, 1, self.plot_width(), None, false, kit))
            .children(attempts.into_iter().take(MAX_SHOWN).map(|attempt| {
                row().child(quiet(format!("#{} · {}", attempt.id, time(attempt.at_ms)), kit))
                    .children((attempt.id != record.id).then(|| self.link(
                        format!("watch-attempt-{}", attempt.id),
                        "Inspect attempt",
                        Screen::Investigation,
                        Some(attempt.id),
                    )))
            })))
    }

    pub(super) fn related<'b>(&'b self, record: &Observation) -> Vec<&'b Observation> {
        record
            .decision
            .iter()
            .flat_map(|decision| decision.related.iter())
            .filter(|&&id| id < record.id)
            .filter_map(|&id| self.state.watch.record(id))
            .collect()
    }

    pub(super) fn missing_related(&self, record: &Observation, present: usize) -> Option<El> {
        let expected = record
            .decision
            .as_ref()
            .map_or(0, |decision| decision.related.len());
        let missing = expected.saturating_sub(present);
        (missing > 0).then(|| {
            quiet(
                format!(
                    "{} outside the retained snapshot.",
                    count_label(missing as u64, "linked record")
                ),
                self.kit,
            )
            .key("watch-missing-evidence")
        })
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
        let mut targets = vec![(record.id, None)];
        let mut edge = |id: String, label: String, kind: GraphEdgeKind, target| {
            edges.push(GraphEdge::new("root".into(), id.clone(), kind));
            nodes.push(GraphNode::new(id, label));
            targets.push(target);
        };
        for (key, value) in [
            ("Host", &record.host),
            ("Address", &record.ip),
            ("Application", &record.app),
            ("SHA-256", &record.sha256),
        ] {
            if value.as_ref().is_some_and(|value| !value.is_empty()) {
                edge(
                    key.into(),
                    key.to_owned(),
                    GraphEdgeKind::Recorded,
                    (record.id, Some(key)),
                );
            }
        }
        for other in related
            .iter()
            .take(9usize.saturating_sub(nodes_for_fields(record)))
        {
            edge(
                other.id.to_string(),
                format!("{} #{}", kind_label(other.kind), other.id),
                observed_link(record, other),
                (other.id, None),
            );
        }
        let selected = targets
            .iter()
            .position(|&(id, field)| {
                self.state.watch.selected == Some(id) && self.state.watch.graph_field == field
            })
            .map(visuals::GraphSelection::Node);
        let mark_targets = targets.clone();
        let graph = visuals::graph_with_selection(
            &nodes,
            &edges,
            1,
            self.plot_width(),
            selected,
            Rc::new(move |state, selection, key, tx| {
                let index = match selection {
                    visuals::GraphSelection::Node(index) => index,
                    visuals::GraphSelection::Edge(index) => index + 1,
                };
                if let Some(&(id, field)) = mark_targets.get(index) {
                    state.select_vigil_observation(id, key, tx);
                    state.watch.graph_field = field;
                }
            }),
            kit,
        );
        if let Some(graph) = graph {
            body = body.child(graph);
        } else if edges.is_empty() {
            body = body.child(quiet(
                "No retained relationships for this observation.",
                kit,
            ));
        } else {
            body = body.children(nodes.iter().zip(targets).enumerate().skip(1).map(
                |(index, (node, (id, field)))| {
                    let key = format!("watch-graph-record-{index}");
                    let opener = key.clone();
                    self.button(ActionButton::new(&node.label).key(key).on_press_tx(
                        move |state: &mut State, tx| {
                            state.select_vigil_observation(id, &opener, tx);
                            state.watch.graph_field = field;
                        },
                    ))
                },
            ));
        }
        if let Some(id) = self.state.watch.selected.filter(|id| *id != record.id) {
            body = body.child(
                self.button(
                    ActionButton::new(format!("Recenter on #{id}"))
                        .key("watch-graph-recenter")
                        .on_press(move |state: &mut State| state.watch.graph_origin = Some(id)),
                ),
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
            .child(heading("Policy-selected local check", kit))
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
        let watch = &self.state.watch;
        let origin = if self.screen == Screen::Graph {
            watch.graph_origin.or(watch.selected)
        } else {
            watch.selected
        };
        let Some(record) = origin.and_then(|id| watch.record(id)) else {
            return self.record_unavailable();
        };
        let related = self.related(record);
        let mut left = if self.screen == Screen::Graph {
            self.graph(record, &related).children(self.inspector())
        } else if let Some(evidence) = self.inspector() {
            stack().child(evidence)
        } else {
            self.evidence(record)
        };
        if record.warning.is_some() {
            left = left.child(
                row()
                    .child(self.link(
                        "watch-open-studio",
                        "Open in Vigil Studio",
                        Screen::Studio,
                        Some(record.id),
                    ))
                    .children(self.state.watch_can_write().then(|| {
                        self.command(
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
                        )
                    })),
            );
        }
        left = left.children(self.request_history(record));
        if !related.is_empty() {
            left = left.child(heading("Earlier evidence", self.kit)).children(
                related
                    .iter()
                    .map(|r| self.record_row(r, Screen::Investigation)),
            );
        }
        left = left.children(self.missing_related(record, related.len()));
        let mut right = stack().child(self.decision(record));
        if record.eligible().len() > 1 {
            right = right.child(self.checks(record));
        }
        stack()
            .child(self.panel(left))
            .child(crate::guided::evidence(right, self.kit))
    }

    pub(super) fn record_unavailable(&self) -> El {
        self.panel(stack()
            .child(heading("Evidence unavailable", self.kit))
            .child(quiet("The selected observation is outside the retained snapshot. Return to the list to choose another record.", self.kit))
            .child(self.link("watch-browse-findings", "Browse findings", Screen::Warnings, None)))
    }

    pub(super) fn local_checks(&self) -> El {
        let kit = self.kit;
        let records: Vec<_> = self
            .snapshot
            .observations
            .iter()
            .rev()
            .filter(|r| r.eligible().len() > 1)
            .collect();
        let selected = match self.state.watch.selected {
            Some(id) => self.state.watch.record(id),
            None if self.state.watch.workspace => None,
            None => records.first().copied(),
        };
        let mut left = stack().child(heading("Local checks", kit)).child(quiet(
            "Choose a record to inspect using only retained workstation data.",
            kit,
        ));
        if self.state.watch.workspace {
            left = left.child(self.link(
                "watch-settings",
                "Scope and providers",
                Screen::Settings,
                None,
            ));
        }
        if let Some(record) = selected {
            left = left.child(self.evidence(record));
            if record.eligible().len() > 1 {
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
        } else if self.state.watch.selected.is_some() {
            left = left.child(self.record_unavailable());
        } else {
            left = left.child(quiet("Choose an available observation to continue.", kit));
        }
        self.columns(
            self.panel(left),
            self.panel(self.records("Available records", &records, self.screen)),
        )
    }

    pub(super) fn studio(&self) -> El {
        let kit = self.kit;
        let finding = self.state.watch.selected;
        let selected = finding.and_then(|id| self.state.watch.record(id));
        let hours = &self.snapshot.hours;
        let focus = self
            .state
            .watch
            .interface
            .as_deref()
            .or_else(|| hours.last().map(|h| h.subject.as_str()));
        let mut left = stack()
            .child(heading("Traffic by hour", kit))
            .child(quiet("Local time · Gaps indicate unobserved time.", kit));
        left = left.child(quiet(TRAFFIC_SCOPE, kit));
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
                                .on_press_tx(move |s: &mut State, tx| {
                                    if let Some(InspectorTarget::Interval { .. }) =
                                        s.watch.inspector
                                    {
                                        s.close_vigil_inspector(tx);
                                    }
                                    s.watch.offset = 0;
                                    s.watch.interface = Some(name.clone());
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
            let peak = samples
                .iter()
                .map(|h| h.received.max(h.sent))
                .max()
                .unwrap_or(0);
            let (unit, scale) = traffic_scale(peak);
            let marks = samples
                .iter()
                .rev()
                .map(|hour| {
                    let label = time(hour.start_ms);
                    let value = |bytes: u64| {
                        serde_json::Number::from_f64(bytes as f64 / scale)
                            .expect("scaled u64 traffic is finite")
                    };
                    let mut mark = ChartMark::new(label, value(hour.received));
                    mark.comparison = Some(value(hour.sent));
                    mark
                })
                .collect();
            let mut data = ChartData::new(ChartKind::Paired, unit, marks);
            data.comparison_labels = Some(["Sent".into(), "Received".into()]);
            let intervals: Vec<_> = samples
                .iter()
                .rev()
                .map(|hour| (hour.start_ms, hour.subject.clone()))
                .collect();
            let selected = intervals.iter().position(|(start_ms, interface)| {
                self.state.watch.inspector.as_ref()
                    == Some(&InspectorTarget::Interval {
                        start_ms: *start_ms,
                        interface: interface.clone(),
                    })
            });
            left = left.child(heading(subject, kit).wrap_anywhere()).children(
                visuals::chart_with_selection(
                    &data,
                    1,
                    self.plot_width(),
                    selected,
                    Rc::new(move |state, index, key, tx| {
                        if let Some((start_ms, interface)) = intervals.get(index) {
                            state.select_vigil_interval(*start_ms, interface, key, tx);
                        }
                    }),
                    kit,
                ),
            );
            left = left.children(self.inspector());
            for hour in samples {
                let start_ms = hour.start_ms;
                let interface = hour.subject.clone();
                let key = format!("watch-interval-{start_ms}");
                let opener = key.clone();
                left = left.child(
                    self.button(
                        ActionButton::new(format!("Inspect interval · {}", time(start_ms)))
                            .key(key)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.select_vigil_interval(start_ms, &interface, &opener, tx);
                            }),
                    ),
                );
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
            left = left
                .child(quiet("Waiting for the first measured interval.", kit))
                .children(self.inspector());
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
                    "{} · {}",
                    count_label(frequent.len() as u64, "recurring host"),
                    count_label(
                        digests.values().filter(|&&count| count > 1).count() as u64,
                        "repeated file digest"
                    )
                ),
                kit,
            ));
        for (host, count) in frequent.into_iter().take(5) {
            right = right.child(quiet(format!("{host}  ·  {count} records"), kit).wrap_anywhere());
        }
        let total: usize = choices.values().sum();
        right = right.child(heading("Selected checks", kit));
        if total == 0 {
            right = right.child(quiet("No saved choices in these records.", kit));
        } else {
            right = right.child(quiet(format!("How often each check was chosen across {total} saved decisions. Frequency alone does not indicate risk."), kit).wrap());
            let mut ranked: Vec<_> = choices.into_iter().collect();
            ranked.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            for (index, (label, n)) in ranked.into_iter().enumerate() {
                right = right
                    .child(line(format!("{label}  ·  {n} of {total}"), kit).wrap_anywhere())
                    .children(crate::visual_primitives::share_bar(
                        &format!("watch-check-share-{index}"),
                        label,
                        ["selected", "other choices"],
                        n as u64,
                        total as u64,
                        kit,
                    ));
            }
        }
        right = right.child(self.link("watch-studio-files", "Inspect files", Screen::Files, None));
        let patterns = stack()
            .child(self.panel(left))
            .child(crate::guided::evidence(right, kit))
            .children(finding.is_none().then(|| {
                self.link(
                    "watch-history-decision",
                    "Open decision replay",
                    Screen::Replay,
                    None,
                )
            }));
        match selected {
            Some(record) => {
                let related = self.related(record);
                let history = stack()
                    .child(heading("Observation history", kit))
                    .children((!self.state.vigil_inspector_open()).then(|| self.evidence(record)))
                    .children(self.request_history(record))
                    .children(self.missing_related(record, related.len()));
                let decisions = stack().child(self.decision(record)).child(self.link(
                    "watch-history-decision",
                    "Open decision replay",
                    Screen::Replay,
                    Some(record.id),
                ));
                stack()
                    .child(self.panel(history))
                    .child(crate::guided::evidence(decisions, kit))
                    .child(patterns)
            }
            None if finding.is_some() => stack().child(self.record_unavailable()).child(patterns),
            None => patterns,
        }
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
