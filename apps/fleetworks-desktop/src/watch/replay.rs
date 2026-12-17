//! Read-only projection of saved decisions. No polling or command dispatch here.
use std::cmp::Reverse;

use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::InferenceReason;
use fleetworks_contracts::watch::{Kind, Observation};
use rune::El;
use rune::TextEdit;
use rune::Tx;

use super::panels::kind_label;
use super::panels::time;
use super::presentation::row;
use super::presentation::stack;
use super::presentation::View;
use super::Screen;
use super::WatchState;
use crate::app::State;
use crate::presentation::Chapter;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

#[derive(Default)]
pub(super) struct ReplayState {
    search: TextEdit,
    warnings_only: bool,
    pub(super) expanded: bool,
    pub(super) offset: usize,
}

impl ReplayState {
    fn matches(&self, record: &Observation, query: &str) -> bool {
        let Some(decision) = &record.decision else {
            return false;
        };
        (!self.warnings_only || record.warning.is_some())
            && (query.is_empty()
                || format!("#{}", record.id).contains(query)
                || record.subject.to_lowercase().contains(query)
                || kind_label(record.kind).to_lowercase().contains(query)
                || decision.selected.label().to_lowercase().contains(query)
                || time(record.at_ms).to_lowercase().contains(query))
    }

    fn filtered(&self) -> bool {
        self.warnings_only || !self.search.text.trim().is_empty()
    }
}

impl WatchState {
    pub(super) fn preview_latest_decision(&mut self) {
        if self.screen != Some(Screen::Replay) || self.selected.is_some() {
            return;
        }
        let query = self.replay.search.text.trim().to_lowercase();
        self.selected = self
            .snapshot
            .iter()
            .flat_map(|s| &s.observations)
            .filter(|record| self.replay.matches(record, &query))
            .max_by_key(|record| (record.at_ms, record.id))
            .map(|record| record.id);
    }
}

impl State {
    pub(super) fn select_replay_record(&mut self, id: u64, from_feed: bool, tx: &mut Tx) {
        if self.watch.screen != Some(Screen::Replay)
            || self
                .watch
                .record(id)
                .is_none_or(|record| record.decision.is_none())
            || !self.focus_vigil_record(id, tx)
        {
            return;
        }
        if self.watch.inspector.is_some() {
            self.close_vigil_inspector(tx);
        }
        self.watch.replay.expanded = false;
        if from_feed {
            tx.focus("watch-replay-details", tx.focus_visible());
            tx.scroll_into_view("watch-replay-summary");
        }
    }
}

fn check_question(action: Action, record: &Observation) -> &'static str {
    match action {
        Action::FileHistory => "Has Vigil seen this file digest before?",
        Action::LinkHost if record.kind == Kind::Request => {
            "Which earlier files mention the requested host?"
        }
        Action::LinkHost => "Which earlier requests mention this file’s host?",
        Action::Baseline => "How does traffic compare with earlier samples on this interface?",
        Action::Applications => "Which applications appear in the recorded activity?",
        Action::Destination => "Has Vigil seen this destination before?",
        Action::ReviewJob => "Which earlier requests belong to this job?",
        Action::Wait => "Why did Vigil defer the next check?",
    }
}

fn check_detail(action: Action, record: &Observation) -> String {
    match action {
        Action::Baseline if record.duration_ms > 0 => format!(
            "{} sent · {} received over {} ms",
            super::panels::size(record.sent),
            super::panels::size(record.received),
            record.duration_ms
        ),
        Action::LinkHost | Action::Destination => record
            .host
            .as_deref()
            .filter(|h| !h.trim().is_empty())
            .or(record.ip.as_deref())
            .unwrap_or(&record.detail)
            .to_owned(),
        Action::ReviewJob => record
            .job_id
            .clone()
            .unwrap_or_else(|| record.detail.clone()),
        _ => record.detail.clone(),
    }
}

fn selection_reason(reason: InferenceReason) -> &'static str {
    match reason {
        InferenceReason::ModelSelected => "The local model selected this check.",
        InferenceReason::ModelWait => "The local model chose to wait.",
        InferenceReason::LowConfidence => {
            "Confidence fell below the required threshold, so Vigil waited for more evidence."
        }
        InferenceReason::ModelUnavailable => {
            "The model was unavailable, so Vigil waited for more evidence."
        }
        InferenceReason::WaitOnlyEligible => "Waiting was the only eligible choice.",
        _ => "The recorded selection reason is unsupported by this version.",
    }
}

impl View<'_> {
    /// The feed is newest first, while the timeline reads from left to right.
    /// Resolve each destination by saved ID, never by the position of a live row.
    pub(super) fn replay_heading(&self, records: &[&Observation]) -> El {
        let title = heading("Decision replay", self.kit);
        let Some(chapter) = records
            .iter()
            .position(|r| Some(r.id) == self.state.watch.selected)
            .and_then(|index| Chapter::at(records, index))
        else {
            return title;
        };
        let selected = chapter.selected.id;
        let step = |key: &'static str, label: &'static str, index: Option<usize>| {
            let target = index.map(|i| records[i].id);
            self.button(
                ActionButton::new(label)
                    .key(key)
                    .disabled(target.is_none())
                    .on_press_tx(move |state: &mut State, tx| {
                        if state.watch.selected != Some(selected) {
                            return;
                        }
                        if let Some(id) = target {
                            state.select_replay_record(id, true, tx);
                        }
                    }),
            )
        };
        row()
            .child(title)
            .child(step("watch-replay-older", "Earlier", chapter.next()))
            // Records arrive newest first. The timeline and its pager run oldest to newest.
            .child(
                crate::presentation::dots(
                    chapter.count - 1 - chapter.index,
                    chapter.count,
                    self.kit,
                )
                .key("watch-replay-position")
                .role("status"),
            )
            .child(step("watch-replay-newer", "Later", chapter.previous()))
    }

    pub(super) fn replay_workspace(&self) -> El {
        let kit = self.kit;
        let watch = &self.state.watch;
        let replay = &watch.replay;
        let query = replay.search.text.trim().to_lowercase();
        let mut records: Vec<_> = self
            .snapshot
            .observations
            .iter()
            .filter(|record| replay.matches(record, &query))
            .collect();
        records.sort_unstable_by_key(|record| Reverse((record.at_ms, record.id)));
        let mut body = stack().key("watch-replay-workspace");
        if records.is_empty() {
            let any = self
                .snapshot
                .observations
                .iter()
                .any(|r| r.decision.is_some());
            body = body.child(
                self.panel(stack().child(heading("Decision replay", kit)).child(quiet(
                    if any {
                        "No saved decisions match these filters."
                    } else {
                        "No saved decisions in this snapshot."
                    },
                    kit,
                ))),
            );
        } else {
            body = body.child(
                self.observation_timeline(&records)
                    .key("watch-replay-timeline"),
            );
        }
        if let Some(id) = watch.selected {
            body = body.child(match watch.record(id) {
                Some(record) => self
                    .replay_summary(record, replay.filtered() && !replay.matches(record, &query)),
                None => self.record_unavailable(),
            });
        }
        body = body.children(self.inspector());
        let mut filters = row()
            .child(
                rune_kit::TextInput::new(&replay.search)
                    .label("Search saved decisions")
                    .placeholder("Search saved decisions")
                    .width(Some((self.width - 32.0).min(320.0)))
                    .on_edit(|state: &mut State| &mut state.watch.replay.search)
                    .on_change(|state: &mut State, _| state.watch.replay.offset = 0)
                    .build(kit)
                    .key("watch-replay-search")
                    .min_w(0.0),
            )
            .child(
                self.button(
                    ActionButton::new(if replay.warnings_only {
                        "Show all"
                    } else {
                        "Warnings only"
                    })
                    .key("watch-replay-warnings")
                    .on_press(|state: &mut State| {
                        let replay = &mut state.watch.replay;
                        replay.warnings_only = !replay.warnings_only;
                        replay.offset = 0;
                    }),
                ),
            );
        if replay.filtered() {
            filters = filters.child(
                self.button(
                    ActionButton::new("Clear filters")
                        .key("watch-replay-clear")
                        .on_press_tx(|state: &mut State, tx| {
                            state.watch.replay.search = TextEdit::new("");
                            state.watch.replay.warnings_only = false;
                            state.watch.replay.offset = 0;
                            state.watch.preview_latest_decision();
                            tx.focus("watch-replay-search", tx.focus_visible());
                        }),
                ),
            );
        }
        let feed = stack()
            .key("watch-replay-feed")
            .child(heading("Saved decisions · newest first", kit))
            .child(filters);
        body.child(self.feed_rows(feed, &records))
    }

    fn replay_summary(&self, record: &Observation, outside: bool) -> El {
        let kit = self.kit;
        let id = record.id;
        let mut body = stack()
            .key("watch-replay-summary")
            .child(
                row()
                    .child(self.badge(record))
                    .child(quiet(
                        format!("{} #{id} · {}", kind_label(record.kind), time(record.at_ms)),
                        kit,
                    ))
                    .children(
                        outside
                            .then(|| quiet("Outside this filter", kit).key("watch-replay-outside")),
                    ),
            )
            .child(heading(&record.subject, kit).wrap_anywhere())
            .children(
                record
                    .warning
                    .as_ref()
                    .map(|text| line(text, kit).color(StatusTone::Warn.fg()).wrap_anywhere()),
            );
        let Some(d) = &record.decision else {
            return self.panel(
                body.child(quiet("No recorded tool decision.", kit)).child(
                    self.button(
                        ActionButton::new("Browse saved decisions")
                            .key("watch-replay-browse")
                            .on_press_tx(|_: &mut State, tx| {
                                tx.focus("watch-replay-search", true);
                                tx.scroll_into_view("watch-replay-search");
                            }),
                    ),
                ),
            );
        };
        let card = |title: &str, text: &str| {
            stack()
                .gap(4.0)
                .child(quiet(title, kit).color(StatusTone::Cyan.fg()))
                .child(line(text, kit).wrap_anywhere())
        };
        let check = card("Selected check", d.selected.label())
            .child(quiet(check_detail(d.selected, record), kit).wrap_anywhere());
        let mut outcome = card(
            "Saved result",
            if d.result.trim().is_empty() {
                "No result recorded."
            } else {
                &d.result
            },
        );
        if d.selected == Action::LinkHost {
            let counterpart = if record.kind == Kind::Request {
                Kind::File
            } else {
                Kind::Request
            };
            if let Some(host) = record.host.as_deref().filter(|h| !h.trim().is_empty()) {
                for related in self
                    .related(record)
                    .into_iter()
                    .filter(|r| r.kind == counterpart && r.host.as_deref() == Some(host))
                    .take(3)
                {
                    outcome = outcome.child(
                        quiet(format!("#{} · {}", related.id, related.subject), kit)
                            .wrap_anywhere(),
                    );
                }
            }
            outcome = outcome.child(
                quiet(
                    "A shared host alone cannot identify which file initiated a request.",
                    kit,
                )
                .wrap_anywhere(),
            );
        }
        body = body.child(crate::presentation::lesson_heading(
            check_question(d.selected, record),
            kit,
        ));
        let connector = |arrow: &str| {
            heading(arrow, kit)
                .color(StatusTone::Cyan.fg())
                .a11y_hidden()
        };
        body = body.child(if self.width >= 820.0 {
            rune::row()
                .w_full()
                .gap(14.0)
                .child(rune::col().w(310.0).child(check))
                .child(connector("→"))
                .child(rune::col().min_w(0.0).grow(1.0).child(outcome))
        } else {
            stack().child(check).child(connector("↓")).child(outcome)
        });
        let expanded = self.state.watch.replay.expanded;
        body = body.child(
            row()
                .child(self.link(
                    "watch-focus",
                    "Open investigation",
                    Screen::Investigation,
                    Some(id),
                ))
                .child(
                    self.button(
                        ActionButton::new(if expanded {
                            "Hide decision details"
                        } else {
                            "How this was chosen"
                        })
                        .key("watch-replay-details")
                        .on_press(|state: &mut State| {
                            state.watch.replay.expanded = !state.watch.replay.expanded
                        }),
                    ),
                )
                .child(
                    self.button(
                        ActionButton::new("Inspect")
                            .key("watch-replay-inspect")
                            .on_press_tx(move |state: &mut State, tx| {
                                state.select_vigil_observation(id, "watch-replay-inspect", tx)
                            }),
                    ),
                ),
        );
        if expanded {
            let related = self.related(record);
            let earlier = related
                .iter()
                .map(|r| format!("#{}", r.id))
                .collect::<Vec<_>>()
                .join(", ");
            let choices = d
                .ranked
                .iter()
                .enumerate()
                .map(|(index, action)| format!("{}. {}", index + 1, action.label()))
                .collect::<Vec<_>>()
                .join("   ");
            body = body.child(
                stack()
                    .key("watch-replay-receipt")
                    .child(
                        line(
                            d.inference
                                .as_ref()
                                .map_or("No selection reason was recorded.", |receipt| {
                                    selection_reason(receipt.reason)
                                }),
                            kit,
                        )
                        .wrap_anywhere(),
                    )
                    .child(quiet(format!("Model · {}", d.model), kit).wrap_anywhere())
                    .child(card(
                        "Ranked choices",
                        if choices.is_empty() {
                            "No ranking recorded."
                        } else {
                            &choices
                        },
                    ))
                    .child(card(
                        "Earlier evidence",
                        if earlier.is_empty() {
                            "No linked records available."
                        } else {
                            &earlier
                        },
                    ))
                    .children(self.missing_related(record, related.len())),
            );
        }
        self.panel(body)
    }
}
