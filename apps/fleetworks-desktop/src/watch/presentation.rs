use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Snapshot;
use rune::Cx;
use rune::El;
use rune_kit::Kit;

use super::Confirmation;
use super::Screen;
use crate::accessibility::ViewPreferences;
use crate::app::State;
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

pub(crate) fn launcher(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let description = if state.watch.snapshot.as_ref().is_some_and(|s| s.enabled) {
        "Last seen monitoring files and network activity"
    } else {
        "Inspect scoped files and device network activity"
    };
    let tile = row()
        .key("workstation-app-watch")
        .role("listitem")
        .padding(12.0)
        .radius(12.0)
        .child(rune::icon(&icons::WATCH, 24.0).color(StatusTone::Accent.fg()))
        .child(
            rune::col()
                .min_w(145.0)
                .grow(1.0)
                .gap(3.0)
                .child(heading("Vigil", kit))
                .child(quiet(description, kit)),
        )
        .child(
            ActionButton::new("Open Vigil")
                .key("watch-open")
                .finish(MetalFinish::Fractured)
                .on_press_tx(|s: &mut State, tx| s.open_watch(Screen::Warnings, None, tx))
                .build(kit, preferences, None),
        );
    material::glass_panel(tile, preferences)
}

pub(crate) fn collection(kit: &Kit) -> El {
    crate::data_catalog::avatar("watch-collection", "Vigil", &icons::WATCH, 86.0, kit)
        .on_press_tx(|s: &mut State, tx| s.open_watch(Screen::Studio, None, tx))
}

pub(crate) fn tools_entry(preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Vigil tools")
        .icon(&icons::WATCH)
        .key("watch-device-tools")
        .on_press_tx(|s: &mut State, tx| s.open_watch(Screen::Tools, None, tx))
        .build(kit, preferences, None)
}

pub(super) struct View<'a> {
    pub(super) state: &'a State,
    pub(super) snapshot: &'a Snapshot,
    pub(super) screen: Screen,
    pub(super) kit: &'a Kit,
    preferences: ViewPreferences,
    width: f32,
}

impl View<'_> {
    pub(super) fn button(&self, action: ActionButton) -> El {
        action.build(self.kit, self.preferences, None)
    }

    pub(super) fn locked(&self) -> bool {
        !self.state.watch_can_write()
            || self.state.watch.writing
            || self.state.watch.confirm.is_some()
    }

    pub(super) fn command(&self, key: impl Into<String>, label: &str, cmd: Command) -> El {
        self.button(
            ActionButton::new(label)
                .key(key)
                .disabled(
                    !self.state.watch_permitted(&cmd)
                        || self.state.watch.writing
                        || self.state.watch.confirming(),
                )
                .on_press_tx(move |s: &mut State, tx| {
                    s.watch_command(cmd.clone());
                    tx.scroll_to_y("watch-scroll", 0.0);
                }),
        )
    }

    pub(super) fn review(&self, key: &str, label: &str, request: Confirmation) -> El {
        self.button(
            ActionButton::new(label)
                .key(key)
                .disabled(self.locked())
                .finish(MetalFinish::GoldCta)
                .on_press_tx(move |s: &mut State, tx| {
                    s.watch.confirm = Some(request.clone());
                    tx.focus("watch-cancel", true);
                    tx.scroll_to_y("watch-scroll", 0.0);
                }),
        )
    }

    pub(super) fn link(
        &self,
        key: impl Into<String>,
        label: impl Into<String>,
        screen: Screen,
        id: Option<u64>,
    ) -> El {
        let active = self.screen == screen && id == self.state.watch.selected;
        self.button(
            ActionButton::new(label)
                .key(key)
                .finish(if active {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Gunmetal
                })
                .on_press_tx(move |s: &mut State, tx| s.open_watch(screen, id, tx)),
        )
    }

    pub(super) fn panel(&self, body: El) -> El {
        material::glass_panel(body.padding(14.0).radius(12.0), self.preferences)
    }

    pub(super) fn plot_width(&self) -> f32 {
        let width = if self.width >= 800.0 {
            self.width - 318.0
        } else {
            self.width
        };
        (width - 32.0).min(1000.0)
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

    fn top(&self) -> El {
        let kit = self.kit;
        let (name, tabs): (&str, &[(Screen, &str, &str)]) = match self.screen {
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
        };
        let mut header = row()
            .child(
                self.button(
                    ActionButton::icon_only("Back", &icons::CHEVRON_LEFT)
                        .key("watch-back")
                        .on_press_tx(State::leave_watch),
                ),
            )
            .child(rune::icon(&icons::WATCH, 24.0).color(StatusTone::Accent.fg()))
            .child(
                rune::text(name)
                    .font(rune::TextStyle {
                        size: 21.0,
                        line_height: 26.0,
                        ..kit.ty.body_medium
                    })
                    .color(kit.c.text_base),
            );
        if self.state.watch.snapshot.is_some() {
            let (label, tone) = if self.state.watch.error.is_some() {
                ("Last snapshot", StatusTone::Warn)
            } else if self.snapshot.enabled {
                ("Monitoring", StatusTone::Ok)
            } else {
                ("Stopped", StatusTone::Neutral)
            };
            header = header
                .child(status_pill(label, None, tone, kit))
                .child(status_pill(
                    access_label(self.snapshot.access),
                    None,
                    StatusTone::Info,
                    kit,
                ));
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
                Screen::Graph | Screen::Investigation | Screen::Replay | Screen::Tools => id,
                _ => None,
            };
            self.link(format!("watch-{key}"), title, screen, selected)
        }));
        stack()
            .child(header)
            .children((self.screen == Screen::Warnings).then(|| {
                stack()
                    .gap(3.0)
                    .child(quiet("Local security awareness", kit))
                    .child(quiet("Stay aware of what changes.", kit))
            }))
            .child(tabs)
    }

    fn confirmation(&self, intent: &Confirmation) -> El {
        let (title, text, action) = match intent {
            Confirmation::Start => (
                "Start Vigil for this workstation?",
                "Vigil records changes under this workstation’s folder and available device network metadata. Other apps may appear in network history. Monitoring continues while Embedded runs, even after you close this view. Stop leaves recorded history in place.",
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
                                        !self.state.watch_can_write() || self.state.watch.writing,
                                    )
                                    .on_press(State::confirm_watch),
                            ),
                        ),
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
                .child(quiet("Reading the workstation snapshot…", self.kit))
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
        if watch.writing {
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
        body = body.child(quiet(&self.snapshot.status, self.kit).wrap_anywhere());
        body.child(match self.screen {
            Screen::Warnings | Screen::Files | Screen::Network => self.monitor(),
            Screen::Investigation | Screen::Graph => self.investigation(),
            Screen::Studio => self.studio(),
            Screen::Replay | Screen::Tools => self.decisions(),
            Screen::Settings => self.settings(),
        })
    }
}

pub(super) fn access_label(access: Access) -> &'static str {
    match access {
        Access::Offline => "Offline",
        Access::Updates => "List updates",
        Access::Review => "Reviewed lookups",
    }
}

pub(crate) fn view(state: &State, cx: &mut Cx<State>, kit: &Kit) -> El {
    if !state.watch_supported() || !state.watch_scope_matches() {
        return quiet("Vigil needs a registered Embedded connection.", kit);
    }
    let empty = Snapshot::default();
    let view = View {
        state,
        kit,
        screen: state.watch.screen.unwrap_or(Screen::Warnings),
        snapshot: state.watch.snapshot.as_ref().unwrap_or(&empty),
        preferences: state
            .accessibility
            .for_view(state.fixture, cx.is_reduced_motion()),
        width: cx
            .layout_size("watch-scroll")
            .or_else(|| cx.layout_size("page-content"))
            .map_or(510.0, |size| (size[0] - 40.0).max(200.0)),
    };
    scroll(view.content(), "watch-scroll")
}
