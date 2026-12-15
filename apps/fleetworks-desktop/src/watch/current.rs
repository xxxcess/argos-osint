use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Hour;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use rune::El;
use rune::Key;
use rune::KeyEvent;

use super::panels::kind_label;
use super::panels::size;
use super::panels::time;
use super::presentation::row;
use super::presentation::stack;
use super::presentation::View;
use super::Screen;
use super::ASK_VIGIL;
use crate::app::State;
use crate::theme;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

impl View<'_> {
    pub(super) fn current_workspace(&self) -> El {
        let kit = self.kit;
        let watch = &self.state.watch;
        let query = watch.search.text.trim().to_lowercase();
        let records: Vec<_> = self
            .snapshot
            .observations
            .iter()
            .rev()
            .filter(|record| {
                (!watch.warnings_only || record.warning.is_some())
                    && (query.is_empty()
                        || record.id.to_string().contains(&query)
                        || record.subject.to_lowercase().contains(&query)
                        || kind_label(record.kind).to_lowercase().contains(&query))
            })
            .collect();
        let search_width = (self.width - 28.0).min(320.0);
        let filters = row()
            .child(
                rune_kit::TextInput::new(&watch.search)
                    .label("Search observations")
                    .placeholder("Search observations")
                    .width(Some(search_width))
                    .on_edit(|state: &mut State| &mut state.watch.search)
                    .on_change(|state: &mut State, _| state.watch.offset = 0)
                    .build(kit)
                    .key("watch-search")
                    .min_w(0.0),
            )
            .child(
                self.button(
                    ActionButton::new(if watch.warnings_only {
                        "Show all"
                    } else {
                        "Warnings only"
                    })
                    .key("watch-warning-filter")
                    .on_press(|state: &mut State| {
                        state.watch.warnings_only = !state.watch.warnings_only;
                        state.watch.offset = 0;
                    }),
                ),
            );
        let mut result = stack().child(self.observation_timeline(&records).key("watch-overview"));
        if !self.state.vigil_inspector_open() && !records.is_empty() {
            let preview = self.warning_preview(&records);
            let activity = self.current_measurements();
            result = if self.width >= 820.0 {
                result.child(
                    rune::row()
                        .w_full()
                        .gap(12.0)
                        .child(preview.grow(1.0).min_w(0.0))
                        .child(rune::col().w(350.0).child(activity)),
                )
            } else {
                result.child(preview).child(activity)
            };
        }
        let feed = stack().key("watch-observations").child(filters);
        result.child(if records.is_empty() {
            feed
        } else {
            self.feed_rows(feed, &records)
        })
    }

    fn warning_preview(&self, records: &[&Observation]) -> El {
        let mut warnings = records
            .iter()
            .copied()
            .filter(|record| record.warning.is_some() && !record.reviewed)
            .peekable();
        let mut panel = stack().padding(12.0).key("vigil-review-preview");
        if warnings.peek().is_none() {
            return panel.child(quiet(
                "No unreviewed warnings in these observations.",
                self.kit,
            ));
        }
        panel = panel.child(heading("Warnings to review", self.kit));
        for record in warnings.take(3) {
            let id = record.id;
            let key = format!("watch-priority-{id}");
            let opener = key.clone();
            panel = panel.child(
                row()
                    .child(
                        rune::icon(&crate::icons::ALERT, 16.0)
                            .color(theme::StatusTone::Warn.fg())
                            .a11y_hidden(),
                    )
                    .child(
                        stack()
                            .min_w(0.0)
                            .grow(1.0)
                            .gap(3.0)
                            .child(heading(&record.subject, self.kit).wrap_anywhere())
                            .child(
                                quiet(record.warning.as_deref().unwrap_or_default(), self.kit)
                                    .wrap_anywhere(),
                            ),
                    )
                    .child(
                        rune_kit::Button::new(format!("Inspect #{id}"))
                            .variant(rune_kit::ButtonVariant::Ghost)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.select_vigil_observation(id, &opener, tx)
                            })
                            .build(self.kit)
                            .key(key),
                    ),
            );
        }
        panel
    }

    fn activity_heading(&self, current: &'static str, saved: &'static str) -> El {
        let title = if self.snapshot_is_stale() || !self.snapshot.enabled {
            saved
        } else {
            current
        };
        heading(title, self.kit).role("heading").label(title)
    }

    pub(super) fn observation_timeline(&self, records: &[&Observation]) -> El {
        let replay = self.screen == Screen::Replay;
        let width = self.width;
        let capacity = ((width - 32.0) / 37.0).floor().clamp(6.0, 24.0) as usize;
        let mut observations: Vec<_> = records.iter().copied().take(capacity).collect();
        let retained = self
            .state
            .watch
            .selected
            .filter(|id| !observations.iter().any(|record| record.id == *id))
            .and_then(|id| records.iter().copied().find(|record| record.id == id));
        if let Some(record) = retained {
            observations.pop();
            observations.push(record);
        }
        observations.sort_by_key(|record| (record.at_ms, record.id));
        let warnings = records
            .iter()
            .filter(|r| r.warning.is_some() && !r.reviewed)
            .count();
        let context_count = if replay {
            (records.iter().filter(|r| r.reviewed).count(), "Reviewed")
        } else {
            let gaps = records.iter().filter(|r| r.kind == Kind::Gap).count();
            (
                gaps,
                if gaps == 1 {
                    "Coverage gap"
                } else {
                    "Coverage gaps"
                },
            )
        };
        let mut body = stack()
            .child(if replay {
                heading("Decision replay", self.kit)
            } else {
                self.activity_heading("Observation timeline", "Saved observations")
            })
            .child(
                row().gap(16.0).children(
                    [
                        (
                            records.len(),
                            if replay {
                                if records.len() == 1 {
                                    "Decision"
                                } else {
                                    "Decisions"
                                }
                            } else if records.len() == 1 {
                                "Observation"
                            } else {
                                "Observations"
                            },
                            theme::StatusTone::Cyan,
                        ),
                        (warnings, "Needs review", theme::StatusTone::Warn),
                        (context_count.0, context_count.1, theme::StatusTone::Neutral),
                    ]
                    .into_iter()
                    .map(|(count, label, tone)| {
                        rune::row()
                            .center_y()
                            .gap(5.0)
                            .child(
                                crate::views::task_heading(count.to_string(), self.kit)
                                    .color(tone.fg()),
                            )
                            .child(quiet(label, self.kit))
                    }),
                ),
            );
        if observations.is_empty() {
            return self.panel(body.child(crate::views::empty_workspace(
                &crate::icons::WATCH,
                if self.snapshot.observations.is_empty() {
                    "No observations are available."
                } else {
                    "No matching observations"
                },
                if self.snapshot.observations.is_empty() {
                    "File and network changes appear here during observation."
                } else {
                    "Check the search and warning filter."
                },
                self.kit,
            )));
        }
        let selected = self.state.watch.selected;
        let live = !replay && self.snapshot.enabled && !self.snapshot_is_stale();
        let key = |id| format!("watch-timeline-{id}");
        let mut track = row()
            .label(if replay {
                "Saved decisions in time order"
            } else {
                "Observation timeline marks"
            })
            .role("group")
            .padding(5.0)
            .radius(6.0)
            .fill(rune::Color::TRANSPARENT);
        for (index, record) in observations.iter().enumerate() {
            let id = record.id;
            let mark_key = key(id);
            let previous = index
                .checked_sub(1)
                .map(|index| key(observations[index].id));
            let next = observations.get(index + 1).map(|record| key(record.id));
            let active = selected == Some(id);
            let current = live
                && self
                    .snapshot
                    .session_after_id
                    .is_some_and(|cutoff| id > cutoff);
            let (symbol, color, status) = if record.kind == Kind::Gap {
                ("┆", "#647587", "Coverage gap")
            } else if record.warning.is_some() {
                (
                    "▲",
                    if record.reviewed {
                        "#8999A9"
                    } else {
                        "#E5B869"
                    },
                    if record.reviewed {
                        "Reviewed warning"
                    } else {
                        "Warning"
                    },
                )
            } else if current {
                ("│", "#24DCE3", "Current session")
            } else {
                ("│", "#647587", "Retained")
            };
            let ink = theme::hex(color);
            let label = format!(
                "{status} · {} #{id} · {}",
                kind_label(record.kind),
                time(record.at_ms)
            );
            track = track.child(
                rune::row()
                    .key(mark_key.clone())
                    .role("button")
                    .label(label.clone())
                    .help(label)
                    .checked(active)
                    .focusable(true)
                    .focus_ring(2.0, 2.0, theme::hex("#72E9FF"))
                    .size(30.0, 31.0)
                    .radius(4.0)
                    .center()
                    .hover(self.kit.c.hover)
                    .fill(ink.alpha(if active { 0.34 } else { 0.075 }))
                    .border(if active { 2.0 } else { 0.0 }, theme::hex("#72E9FF"))
                    .child(
                        rune::text(symbol)
                            .font(self.kit.ty.body_medium)
                            .color(ink)
                            .a11y_hidden(),
                    )
                    .on_press_tx(move |state: &mut State, tx| {
                        if replay {
                            state.select_replay_record(id, false, tx);
                        } else {
                            state.select_vigil_observation(id, &mark_key, tx)
                        }
                    })
                    .on_key(move |_: &mut State, event: &KeyEvent, tx| {
                        if event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.shift {
                            return false;
                        }
                        let destination = match event.key {
                            Key::Left => previous.as_deref(),
                            Key::Right => next.as_deref(),
                            Key::Escape => Some(if replay {
                                "watch-back"
                            } else {
                                "watch-current-view"
                            }),
                            _ => None,
                        };
                        if let Some(destination) = destination {
                            tx.focus(destination, true);
                            return true;
                        }
                        false
                    }),
            );
        }
        body = body.child(track);
        let cursor = observations
            .iter()
            .find(|record| Some(record.id) == selected);
        let caption = if replay {
            format!(
                "{} marks in time order · Select a mark to replay a saved check",
                observations.len()
            )
        } else {
            cursor.map_or_else(
                || {
                    format!(
                        "{} marks in time order · Select a mark to inspect",
                        observations.len()
                    )
                },
                |record| format!("Selected #{} · {}", record.id, time(record.at_ms)),
            )
        };
        body = body.child(
            quiet(&caption, self.kit)
                .wrap_anywhere()
                .label(caption.clone())
                .key("watch-timeline-cursor"),
        );
        self.panel(body)
    }

    fn current_measurements(&self) -> El {
        let observations = &self.snapshot.observations;
        let kit = self.kit;
        let outbound = observations
            .iter()
            .rev()
            .find(|record| record.kind == Kind::Interface && record.duration_ms > 0)
            .map_or_else(
                || "Interface outbound measurements unavailable".to_owned(),
                |record| {
                    format!(
                        "{} sent · {:.1} s measured · {}",
                        size(record.sent),
                        record.duration_ms as f64 / 1000.0,
                        time(record.at_ms)
                    )
                },
            );
        let file = observations
            .iter()
            .rev()
            .find(|record| matches!(record.kind, Kind::File | Kind::Removed))
            .map_or_else(
                || "No retained file changes".to_owned(),
                |record| format!("Last file change · {}", time(record.at_ms)),
            );
        stack()
            .padding(12.0)
            .child(self.activity_heading("Latest device activity", "Last recorded activity"))
            .child(quiet(outbound, kit).wrap_anywhere())
            .child(quiet(file, kit))
    }

    pub(super) fn inspector_observation(&self, record: &Observation) -> El {
        let id = record.id;
        let can_ask =
            self.state.supports_vigil_assistant() && self.state.can_start_inbox_explanation();
        let ready = self.state.vigil_source_ready(id);
        let mut body = stack()
            .children(
                self.state
                    .watch
                    .graph_field
                    .map(|field| heading(field, self.kit)),
            )
            .child(self.evidence(record))
            .child(
                row()
                    .children(can_ask.then(|| {
                        self.button(
                            ActionButton::new("Ask Assistant")
                                .key(ASK_VIGIL)
                                .disabled(!ready)
                                .on_press_tx(move |state: &mut State, tx| {
                                    state.activate_vigil_assistant(id, tx)
                                }),
                        )
                    }))
                    .child(
                        self.button(
                            ActionButton::new("Investigate in Studio")
                                .key("watch-investigate-in-studio")
                                .on_press_tx(move |state: &mut State, tx| {
                                    state.open_studio_observation(
                                        id,
                                        "watch-investigate-in-studio",
                                        tx,
                                    );
                                }),
                        ),
                    )
                    .child(
                        self.button(
                            ActionButton::new("Relationships")
                                .key("watch-inspector-relationships")
                                .on_press_tx(move |state: &mut State, tx| {
                                    state.close_vigil_inspector(tx);
                                    state.open_watch(
                                        Screen::Graph,
                                        Some(id),
                                        "watch-inspector-relationships",
                                        tx,
                                    );
                                }),
                        ),
                    ),
            )
            .children((!ready).then(|| {
                quiet(
                    "Waiting for current evidence. Check Vigil status before continuing.",
                    self.kit,
                )
                .wrap_anywhere()
            }));
        if record.warning.is_some() && self.state.watch_can_write() {
            body = body.child(self.command(
                "watch-inspector-review",
                if record.reviewed {
                    "Reopen warning"
                } else {
                    "Mark reviewed"
                },
                Command::Review {
                    id,
                    reviewed: !record.reviewed,
                },
            ));
        }
        body
    }

    pub(super) fn interval_detail(&self, hour: &Hour) -> El {
        stack()
            .child(line(
                format!("{} out · {} in", size(hour.sent), size(hour.received)),
                self.kit,
            ))
            .child(quiet(
                format!(
                    "{} samples · {:.1} s measured",
                    hour.samples,
                    hour.duration_ms as f64 / 1000.0
                ),
                self.kit,
            ))
            .child(quiet(
                "Select an exact observation to ask Assistant.",
                self.kit,
            ))
    }
}
