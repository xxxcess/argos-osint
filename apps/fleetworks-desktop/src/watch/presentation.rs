use std::rc::Rc;

use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Snapshot;
use rune::Cx;
use rune::El;
use rune_kit::Kit;

use super::panels::time;
use super::Confirmation;
use super::InspectorTarget;
use super::Screen;
use super::SCROLL;
use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::data_catalog::VIGIL_COLLECTION;
use crate::evidence_inspector;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components::status_pill;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;
use crate::views::scroll;

pub(super) fn row() -> El {
    rune::row()
        .center_y()
        .flex_wrap()
        .w_full()
        .min_w(0.0)
        .gap(7.0)
}

pub(super) fn stack() -> El {
    rune::col().w_full().min_w(0.0).gap(8.0)
}

pub(crate) fn collection(kit: &Kit) -> El {
    crate::data_catalog::avatar(VIGIL_COLLECTION, "Vigil", &icons::WATCH, 86.0, kit)
        .on_press_tx(|s: &mut State, tx| s.open_watch(Screen::Studio, None, VIGIL_COLLECTION, tx))
}

pub(crate) fn tools_entry(preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Vigil tools")
        .icon(&icons::WATCH)
        .key("watch-device-tools")
        .on_press_tx(|s: &mut State, tx| {
            s.open_watch(Screen::Tools, None, "watch-device-tools", tx)
        })
        .build(kit, preferences, None)
}

pub(super) struct View<'a> {
    pub(super) state: &'a State,
    pub(super) snapshot: &'a Snapshot,
    pub(super) screen: Screen,
    pub(super) kit: &'a Kit,
    preferences: ViewPreferences,
    pub(super) width: f32,
}

impl View<'_> {
    pub(super) fn button(&self, action: ActionButton) -> El {
        action.build(self.kit, self.preferences, None)
    }

    pub(super) fn locked(&self) -> bool {
        !self.state.watch_can_write()
            || self.state.watch.writing()
            || self.state.watch.confirm.is_some()
    }

    pub(super) fn command(&self, key: impl Into<String>, label: &str, cmd: Command) -> El {
        self.button(
            ActionButton::new(label)
                .key(key)
                .disabled(
                    !self.state.watch_permitted(&cmd)
                        || matches!(cmd, Command::Review { id, .. } if !self.state.vigil_source_ready(id))
                        || self.state.watch.writing()
                        || self.state.watch.confirming(),
                )
                .on_press_tx(move |s: &mut State, tx| {
                    s.watch_command(cmd.clone());
                    if matches!(cmd, Command::Run { .. }) {
                        tx.scroll_to_y(SCROLL, 0.0);
                    }
                }),
        )
    }

    pub(super) fn review(&self, key: &str, label: &str, request: Confirmation) -> El {
        self.button(
            ActionButton::new(label)
                .key(key)
                .disabled(self.locked())
                .finish(MetalFinish::GoldCta)
                .on_press_tx(move |s: &mut State, tx| s.preview_watch(&request, tx)),
        )
    }

    pub(super) fn link(
        &self,
        key: impl Into<String>,
        label: impl Into<String>,
        screen: Screen,
        id: Option<u64>,
    ) -> El {
        let key = key.into();
        let active = self.screen == screen && id == self.state.watch.selected;
        let warning = id.filter(|&id| {
            screen == Screen::Investigation
                && self
                    .state
                    .watch
                    .record(id)
                    .is_some_and(|record| record.warning.is_some())
        });
        self.button(
            ActionButton::new(label)
                .key(key.clone())
                .finish(if active {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Gunmetal
                })
                .on_press_tx(move |s: &mut State, tx| {
                    if let Some(warning) = warning {
                        s.investigate_watch_warning(warning, &key, tx);
                    } else {
                        s.open_watch(screen, id, &key, tx);
                    }
                }),
        )
    }

    pub(super) fn panel(&self, body: El) -> El {
        material::glass_panel(body.padding(14.0).radius(12.0), self.preferences)
    }

    pub(super) fn plot_width(&self) -> f32 {
        (self.width - 32.0).min(1000.0)
    }

    pub(super) fn columns(&self, left: El, right: El) -> El {
        if self.width >= 800.0 {
            rune::row()
                .w_full()
                .min_w(0.0)
                .gap(12.0)
                .child(rune::col().grow(1.0).min_w(0.0).child(left))
                .child(rune::col().w(306.0).child(right))
        } else {
            stack().child(left).child(right)
        }
    }

    pub(super) fn snapshot_is_stale(&self) -> bool {
        self.state.watch.stale(
            self.state.clock,
            self.state.fixture || self.state.scoped_logs.window_focused,
        )
    }

    fn status(&self) -> (&'static str, StatusTone) {
        let watch = &self.state.watch;
        match watch.pending.as_ref() {
            Some(Command::Start | Command::WindowStart { .. }) => {
                return ("Starting", StatusTone::Info)
            }
            Some(Command::Stop) => return ("Stopping", StatusTone::Info),
            _ => {}
        }
        if watch.snapshot.is_none() {
            return if watch.error.is_some() {
                ("Coverage unavailable", StatusTone::Warn)
            } else {
                ("Reading status", StatusTone::Info)
            };
        }
        if self.snapshot_is_stale() {
            ("Snapshot stale", StatusTone::Warn)
        } else if self.snapshot.enabled {
            ("Observing", StatusTone::Ok)
        } else {
            ("Off", StatusTone::Neutral)
        }
    }

    fn top(&self) -> El {
        let kit = self.kit;
        let (name, tabs): (&str, &[(Screen, &str, &str)]) = if self.state.watch.workspace {
            (
                "Vigil",
                &[
                    (Screen::Warnings, "Current", "warnings"),
                    (Screen::Files, "Files", "files"),
                    (Screen::Network, "Network", "network"),
                    (Screen::Studio, "History", "history-tab"),
                    (Screen::Tools, "Tools", "tools"),
                ],
            )
        } else {
            match self.screen {
                Screen::Studio | Screen::Replay => (
                    "Vigil Studio",
                    &[
                        (Screen::Studio, "Patterns", "studio"),
                        (Screen::Replay, "Decision replay", "replay"),
                        (Screen::Warnings, "Open Vigil", "warnings"),
                    ],
                ),
                Screen::Tools => (
                    "Vigil tools",
                    &[
                        (Screen::Warnings, "Open Vigil", "warnings"),
                        (Screen::Studio, "Studio", "studio"),
                        (Screen::Settings, "Settings", "settings"),
                    ],
                ),
                Screen::Investigation | Screen::Graph => (
                    "Vigil",
                    &[
                        (Screen::Investigation, "Investigation", "investigation"),
                        (Screen::Graph, "Threat Graph", "graph"),
                        (Screen::Replay, "Replay", "replay"),
                        (Screen::Tools, "Tools", "tools"),
                    ],
                ),
                _ => (
                    if self.screen == Screen::Warnings {
                        "Fleetworks Vigil"
                    } else {
                        "Vigil"
                    },
                    &[
                        (Screen::Warnings, "Warnings", "warnings"),
                        (Screen::Files, "Files", "files"),
                        (Screen::Network, "Network", "network"),
                        (Screen::Studio, "Studio", "studio"),
                        (Screen::Tools, "Tools", "tools"),
                        (Screen::Settings, "Settings", "settings"),
                    ],
                ),
            }
        };
        let route_return = self.state.workspace_return.as_ref().filter(|point| {
            self.state.watch.workspace && point.authority == self.state.origin_revision()
        });
        let back = if let Some(point) = route_return {
            ActionButton::new(format!("Back to {}", point.route.title())).icon(&icons::CHEVRON_LEFT)
        } else if self.state.watch.finding_return().is_some() {
            ActionButton::new("Back to finding").icon(&icons::CHEVRON_LEFT)
        } else {
            ActionButton::icon_only("Back", &icons::CHEVRON_LEFT)
        };
        let (status, tone) = self.status();
        let mut header = row()
            .children(
                (!self.state.watch.workspace
                    || route_return.is_some()
                    || !self.state.watch.return_path.is_empty())
                .then(|| self.button(back.key("watch-back").on_press_tx(State::leave_watch))),
            )
            .child(rune::icon(&icons::WATCH, 24.0).color(StatusTone::Accent.fg()))
            .child(
                rune::text(name)
                    .font(rune::TextStyle {
                        size: 21.0,
                        line_height: 26.0,
                        ..kit.ty.body_medium
                    })
                    .color(kit.c.text_base)
                    .key("watch-current-view")
                    .focusable(self.state.watch.workspace),
            )
            .child(status_pill(status, None, tone, kit).key("watch-session-status"));
        if self.state.watch.workspace {
            if let Some(received_at) = self.state.watch.received_at {
                let age = (self.state.clock - received_at).max(0.0) as u64;
                let label = if self.snapshot_is_stale() && self.snapshot.enabled {
                    format!("Last seen observing · {age}s ago")
                } else {
                    format!("Snapshot · {age}s ago")
                };
                header = header.child(quiet(label, kit));
            }
        }
        if self.state.watch.snapshot.is_some() {
            if !self.snapshot_is_stale() {
                header = header.child(status_pill(
                    access_status(self.snapshot.access),
                    None,
                    StatusTone::Neutral,
                    kit,
                ));
            }
            if self.state.watch.workspace && self.snapshot_is_stale() {
                header = header.child(
                    self.button(
                        ActionButton::new("Check status")
                            .key("watch-check-status")
                            .disabled(self.state.watch.request.is_some())
                            .on_press(|s: &mut State| s.watch_command(Command::Status)),
                    ),
                );
            }
            if self.state.watch_can_write() {
                let toggle = if self.snapshot.enabled {
                    self.command("watch-stop", "Stop", Command::Stop)
                } else {
                    self.review("watch-start", "Start Vigil", Confirmation::Start)
                };
                header = header.child(rune::col().grow(1.0)).child(toggle);
            } else {
                header = header.child(status_pill("Read only", None, StatusTone::Neutral, kit));
            }
        }
        let id = self.state.watch.selected;
        let tabs = row().children(tabs.iter().map(|&(screen, title, key)| {
            let selected = match screen {
                Screen::Graph
                | Screen::Investigation
                | Screen::Studio
                | Screen::Replay
                | Screen::Tools => id,
                _ => None,
            };
            self.link(format!("watch-{key}"), title, screen, selected)
                .border(0.0, rune::Color::TRANSPARENT)
                .box_shadow(rune::Shadow::default())
                .fill(if self.screen == screen {
                    crate::theme::hex(crate::theme::SELECTION_SURFACE)
                } else {
                    rune::Color::TRANSPARENT
                })
        }));
        stack()
            .child(header)
            .children(
                (self.screen == Screen::Warnings && !self.state.watch.workspace).then(|| {
                    stack()
                        .gap(3.0)
                        .child(quiet("Local security awareness", kit))
                        .child(quiet("Stay aware of what changes.", kit))
                }),
            )
            .child(tabs)
    }

    fn confirmation(&self, intent: &Confirmation) -> El {
        let (title, text, action) = match intent {
            Confirmation::Start => (
                "Start Vigil for this workstation?",
                self.state.watch.proposed_scope.map_or("Scope unavailable. Cancel and review settings.",super::inline::Scope::description),
                "Start Vigil",
            ),
            Confirmation::Refresh => (
                "Refresh the IP range list?",
                "Fetch public IPv4 and IPv6 ranges from The Spamhaus Project. The provider sees your connection metadata. File and destination records stay on this device.",
                "Download ranges",
            ),
            Confirmation::Lookup { .. } => (
                "Share one SHA-256 digest with CIRCL?",
                "CIRCL hashlookup receives this complete digest and connection metadata. It could identify your file. The path and file contents stay local. A match alone cannot establish safety.",
                "Send digest",
            ),
        };
        self.panel(
            stack()
                .child(heading(title, self.kit))
                .child(line(text, self.kit))
                .children(matches!(intent,Confirmation::Start).then(||quiet("Samples every five seconds while this view remains open. Stop or close Vigil to end collection. Recorded history stays available.",self.kit)))
                .children(match intent {
                    Confirmation::Start if self.state.watch.proposed_scope.is_some_and(|scope|scope.files) => {
                        self.state.local_backend.state_dir.as_ref().map(|folder| {
                            line(format!("Selected folder · {}", folder.display()), self.kit)
                                .wrap_anywhere()
                        })
                    }
                    _ => None,
                })
                .children(match intent {
                    Confirmation::Lookup { sha256, .. } => Some(
                        line(sha256, self.kit)
                            .wrap_anywhere()
                            .key("watch-digest-preview"),
                    ),
                    _ => None,
                })
                .child(
                    row()
                        .child(
                            self.button(
                                ActionButton::new("Cancel")
                                    .key("watch-cancel")
                                    .on_press_tx(State::leave_watch),
                            ),
                        )
                        .child(
                            self.button(
                                ActionButton::new(action)
                                    .key("watch-confirm")
                                    .finish(MetalFinish::FracturedConfirm)
                                    .disabled(
                                        !self.state.watch_can_write() || self.state.watch.writing(),
                                    )
                                    .on_press(State::confirm_watch),
                            ),
                        ),
                ),
        )
    }

    fn observation_times(&self) -> El {
        let observations = &self.snapshot.observations;
        let latest = observations
            .iter()
            .rev()
            .find(|record| record.kind != Kind::Lookup);
        let warning = observations
            .iter()
            .rev()
            .find(|record| record.warning.is_some());
        let kit = self.kit;
        self.panel(
            row()
                .child(
                    rune::col()
                        .min_w(154.0)
                        .grow(1.0)
                        .gap(3.0)
                        .child(heading("Last observation", kit))
                        .child(quiet(
                            latest.map_or_else(
                                || "None recorded".into(),
                                |record| time(record.at_ms),
                            ),
                            kit,
                        )),
                )
                .child(
                    rune::col()
                        .min_w(154.0)
                        .grow(1.0)
                        .gap(3.0)
                        .child(heading("Last warning", kit))
                        .child(quiet(
                            warning.map_or_else(
                                || "None retained".into(),
                                |record| time(record.at_ms),
                            ),
                            kit,
                        )),
                ),
        )
    }

    fn content(&self) -> El {
        let watch = &self.state.watch;
        let mut body = stack().child(self.top());
        if let Some(message) = &watch.error {
            body = body.child(
                line(message, self.kit)
                    .wrap_anywhere()
                    .color(StatusTone::Warn.fg())
                    .key("watch-error"),
            );
        }
        if watch.snapshot.is_none() {
            return body
                .child(quiet(
                    if watch.error.is_some() {
                        "The current Vigil snapshot is unavailable. Retry when Embedded is ready."
                    } else {
                        "Reading the workstation snapshot…"
                    },
                    self.kit,
                ))
                .child(
                    self.button(
                        ActionButton::new("Retry")
                            .key("watch-retry")
                            .disabled(watch.request.is_some())
                            .on_press(|s: &mut State| s.watch_command(Command::Status)),
                    ),
                );
        }
        if let Some(intent) = &watch.confirm {
            return body.child(self.confirmation(intent));
        }
        if watch.writing() {
            body = body.child(quiet("Waiting for Embedded…", self.kit));
        } else if let Some(message) = &watch.result {
            body = body.child(
                self.panel(
                    stack()
                        .key("watch-result")
                        .child(line(message, self.kit).wrap_anywhere()),
                ),
            );
        }
        if !self.state.watch_can_write() {
            body = body.child(quiet(
                "Backend maintenance permission is required to start or stop Vigil, change provider access or mark a finding reviewed.",
                self.kit,
            ));
        }
        let stale = self.snapshot_is_stale();
        if stale {
            body = body.child(quiet(
                format!(
                    "Last recorded provider access · {}. Provider requests require explicit confirmation.",
                    access_label(self.snapshot.access)
                ),
                self.kit,
            ));
        } else if !self.snapshot.enabled {
            body = body.child(quiet(&self.snapshot.status, self.kit).wrap_anywhere());
        }
        if self.screen == Screen::Warnings
            && self.snapshot.enabled
            && !stale
            && self
                .snapshot
                .observations
                .iter()
                .rev()
                .filter(|record| {
                    record.kind == Kind::Interface
                        && self
                            .snapshot
                            .session_after_id
                            .is_some_and(|cutoff| record.id > cutoff)
                })
                .find_map(|record| record.decision.as_ref())
                .is_some_and(|decision| {
                    decision.selected == Action::Baseline
                        && decision.result.starts_with("Learning · ")
                })
        {
            body = body.child(quiet("Learning a baseline for this interface.", self.kit));
        }
        if !watch.writing() && watch.inspector.is_none() && !stale && watch.error.is_none() {
            if let Some(review) = self.guided_review() {
                if watch.guide.open {
                    return stack().child(review);
                }
                body = body.child(review);
            }
        }
        let stage = match self.screen {
            Screen::Warnings | Screen::Files | Screen::Network => Some(0),
            Screen::Studio => Some(1),
            Screen::Investigation | Screen::Graph => Some(2),
            Screen::Replay => Some(3),
            Screen::Tools | Screen::Settings => None,
        };
        if let Some(stage) = stage {
            body = body.child(
                crate::guided::steps(
                    &["Observe", "Patterns", "Investigate", "Replay"],
                    stage,
                    self.kit,
                )
                .key("watch-guided-steps"),
            );
        } else {
            body = body.children(self.inspector());
        }
        if self.screen == Screen::Warnings && self.state.watch.workspace {
            return body.child(self.current_workspace());
        }
        if self.screen == Screen::Warnings {
            body = body.child(self.observation_times());
        }
        body.child(match self.screen {
            Screen::Warnings | Screen::Files | Screen::Network => self.monitor(),
            Screen::Investigation | Screen::Graph => self.investigation(),
            Screen::Studio => self.studio(),
            Screen::Replay => self.replay_workspace(),
            Screen::Tools => self.local_checks(),
            Screen::Settings => self.settings(),
        })
    }
    pub(super) fn inspector(&self) -> Option<El> {
        if !self.state.vigil_inspector_open() {
            return None;
        }
        let target = self.state.watch.inspector.as_ref()?;
        let (source, evidence) = match target {
            InspectorTarget::Observation(id) => {
                let record = self.state.watch.record(*id);
                let source = record.map_or_else(
                    || format!("Vigil observation #{id}"),
                    |observation| format!("Vigil observation #{id} · {}", time(observation.at_ms)),
                );
                let evidence = match record {
                    Some(record) => self.inspector_observation(record),
                    None => stack().child(quiet(
                        if self.state.watch.exact_unavailable {
                            "This observation is no longer available to this workstation."
                        } else {
                            "Reading the retained observation…"
                        },
                        self.kit,
                    )),
                };
                (source, evidence)
            }
            InspectorTarget::Interval {
                start_ms,
                interface,
            } => {
                let hour = self
                    .snapshot
                    .hours
                    .iter()
                    .find(|hour| hour.start_ms == *start_ms && hour.subject == *interface);
                let evidence = hour.map_or_else(
                    || quiet("The selected measured interval is unavailable.", self.kit),
                    |hour| self.interval_detail(hour),
                );
                (format!("{interface} · {}", time(*start_ms)), evidence)
            }
        };
        let source = quiet(source, self.kit).wrap_anywhere();
        let label = if self.state.vigil_inspector_returns_to_inbox() {
            "Back to Inbox"
        } else {
            "Back to Vigil"
        };
        Some(evidence_inspector::view(
            label,
            source,
            evidence,
            State::return_from_vigil_inspector,
            self.preferences,
            self.kit,
        ))
    }
}

pub(super) fn access_label(access: Access) -> &'static str {
    match access {
        Access::Offline => "Offline",
        Access::Updates => "List updates",
        Access::Review => "Reviewed lookups",
    }
}

fn access_status(access: Access) -> &'static str {
    match access {
        Access::Offline => "External lookups off",
        Access::Updates => "List updates allowed",
        Access::Review => "Confirmed lookups allowed",
    }
}

pub(crate) fn view(state: &State, cx: &mut Cx<State>, kit: &Kit) -> El {
    if !state.watch_supported() || !state.watch_scope_matches() {
        return stack()
            .padding(16.0)
            .child(heading("Vigil is unavailable", kit))
            .child(quiet(
                "Vigil requires a registered Embedded connection with workstation activity access.",
                kit,
            ))
            .child(
                ActionButton::new("Back to Today")
                    .on_press_tx(|state: &mut State, tx| {
                        state.open_workspace_route(
                            crate::workspace_navigation::WorkspaceRoute::Today,
                            tx,
                        );
                    })
                    .build(
                        kit,
                        state
                            .accessibility
                            .for_view(state.fixture, cx.is_reduced_motion()),
                        None,
                    ),
            );
    }
    let empty = Snapshot::default();
    let window = cx.layout_size("app-shell").map_or(1180.0, |size| size[0]);
    let workspace = cx.layout_size("main-area").map_or(window, |size| size[0]);
    let view = View {
        state,
        kit,
        screen: state.watch.screen.unwrap_or(Screen::Warnings),
        snapshot: state.watch.snapshot.as_ref().unwrap_or(&empty),
        preferences: state
            .accessibility
            .for_view(state.fixture, cx.is_reduced_motion()),
        width: (workspace - 40.0).max(200.0),
    };
    let offset = Rc::clone(&state.watch.scroll);
    scroll(view.content(), SCROLL).on_scroll_offset(move |position| offset.set(position.offset[1]))
}
