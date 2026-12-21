//! Registered, read-only history. Only identifiers are held by the view so
//! permission changes and retention expiry cannot leave a second copy visible.
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::watch::Observation;
use rune::{El, Tx};
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::icons;
use crate::ui_components::ActionButton;
use crate::views;
use crate::workspace_navigation::WorkspaceRoute;

const SOURCE: &str = "studio-source-vigil";
const BACK: &str = "studio-vigil-back";
const DETAIL_BACK: &str = "studio-observation-jump-back";
const PAGE: usize = 20;

pub(super) struct History {
    scope: RegisteredContext,
    selected: Option<u64>,
    page: usize,
    from_list: bool,
}

impl State {
    pub(crate) fn studio_vigil_open(&self) -> bool {
        self.studio_workspace.vigil.as_ref().is_some_and(|history| {
            self.watch_supported()
                && self.registration.context.as_ref().is_some_and(|active| {
                    active.same_request_context(&history.scope)
                        && active.workstation_id == history.scope.workstation_id
                })
        })
    }

    pub(crate) fn open_studio_vigil(&mut self, tx: &mut Tx) {
        self.open_studio_vigil_record(None, tx);
    }

    pub(crate) fn studio_vigil_selection(&self) -> Option<u64> {
        self.studio_workspace.vigil.as_ref()?.selected
    }

    pub(crate) fn open_studio_vigil_record(&mut self, selected: Option<u64>, tx: &mut Tx) {
        if !self.watch_supported() {
            return;
        }
        let Some(scope) = self.registration.context.clone() else {
            return;
        };
        self.reset_studio_app_data();
        self.studio_workspace.vigil = Some(History {
            scope,
            selected,
            page: 0,
            from_list: true,
        });
        self.refresh_vigil_data();
        let back = if selected.is_some() {
            DETAIL_BACK
        } else {
            BACK
        };
        tx.focus(back, tx.focus_visible());
        tx.scroll_into_view(back);
    }

    pub(crate) fn open_studio_observation(&mut self, id: u64, opener: &str, tx: &mut Tx) -> bool {
        if id == 0 || self.retained_watch_observation(id).is_none() {
            return false;
        }
        let origin = self.workspace_route();
        let from_list = origin == WorkspaceRoute::Studio && self.studio_vigil_open();
        if !from_list {
            self.preserve_suspended_inbox(|state| {
                state.open_workspace_route(WorkspaceRoute::Studio, tx)
            });
            self.open_studio_vigil(tx);
            if origin != WorkspaceRoute::Studio {
                self.set_workspace_return(origin, opener.to_owned());
            }
        }
        let Some(history) = self.studio_workspace.vigil.as_mut() else {
            return false;
        };
        history.selected = Some(id);
        history.from_list = from_list;
        tx.focus(DETAIL_BACK, tx.focus_visible());
        tx.scroll_into_view(DETAIL_BACK);
        true
    }

    pub(super) fn close_studio_vigil(&mut self, tx: &mut Tx) {
        let Some(history) = self.studio_workspace.vigil.as_mut() else {
            return;
        };
        if history.from_list {
            if let Some(id) = history.selected.take() {
                let key = if self
                    .watch_snapshot()
                    .is_some_and(|snapshot| snapshot.observations.iter().any(|row| row.id == id))
                {
                    format!("studio-vigil-record-{id}")
                } else {
                    BACK.to_owned()
                };
                tx.scroll_into_view(key.clone());
                tx.focus(key, tx.focus_visible());
                return;
            }
        }
        let external = !history.from_list;
        self.studio_workspace.vigil = None;
        if external {
            self.return_to_workspace_route(tx);
            if self.restore_suspended_inbox(tx) || self.workspace_route() != WorkspaceRoute::Studio
            {
                return;
            }
        }
        tx.focus(SOURCE, tx.focus_visible());
        tx.scroll_into_view(SOURCE);
    }

    /// Prepare only the read-only Studio scenes in an effects-disabled fixture.
    #[doc(hidden)]
    pub fn seed_studio_vigil_fixture(&mut self, detail: bool) {
        if !self.fixture {
            return;
        }
        self.seed_watch_fixture("app");
        let mut tx = Tx::default();
        self.open_workspace_route(WorkspaceRoute::Studio, &mut tx);
        self.open_studio_vigil(&mut tx);
        if detail {
            self.open_studio_observation(21, "studio-vigil-record-21", &mut tx);
        }
    }
}

fn timestamp(row: &Observation) -> String {
    i64::try_from(row.at_ms)
        .ok()
        .map(crate::guided::local_time)
        .unwrap_or_else(|| "Time unavailable".into())
}

fn detail(row: &Observation, kit: &Kit) -> El {
    let mut body = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(
            views::heading(&row.subject, kit)
                .role("heading")
                .wrap_anywhere(),
        )
        .child(
            views::quiet(
                format!("Vigil · Observation {} · {}", row.id, timestamp(row)),
                kit,
            )
            .wrap_anywhere(),
        )
        .child(views::line(&row.detail, kit).wrap_anywhere());
    if let Some(warning) = &row.warning {
        let status = if row.reviewed {
            "Reviewed"
        } else {
            "Needs review"
        };
        body = body.child(views::line(format!("{status} · {warning}"), kit).wrap_anywhere());
    }
    for (name, value) in [
        ("App", &row.app),
        ("Host", &row.host),
        ("IP", &row.ip),
        ("Job", &row.job_id),
        ("SHA-256", &row.sha256),
    ] {
        if let Some(value) = value {
            body = body.child(views::quiet(format!("{name} · {value}"), kit).wrap_anywhere());
        }
    }
    if row.sent > 0 || row.received > 0 {
        body = body.child(views::line(
            format!("{} bytes sent · {} bytes received", row.sent, row.received),
            kit,
        ));
    }
    if let Some(decision) = &row.decision {
        body = body
            .child(views::heading("Recorded finding", kit))
            .child(
                views::quiet(
                    format!("{} · {}", decision.model, decision.selected.label()),
                    kit,
                )
                .wrap_anywhere(),
            )
            .child(views::line(&decision.result, kit).wrap_anywhere());
    }
    body
}

pub(super) fn view(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let history = state
        .studio_workspace
        .vigil
        .as_ref()
        .expect("Vigil history");
    let mut body = rune::col().w_full().min_w(0.0).gap(12.0);
    if let Some(id) = history.selected {
        body = body.child(
            ActionButton::new(if history.from_list {
                "Back to observations"
            } else {
                "Back"
            })
            .key(DETAIL_BACK)
            .icon(&icons::CHEVRON_LEFT)
            .on_press_tx(State::close_studio_vigil)
            .build(kit, preferences, None),
        );
        body = body.child(state.retained_watch_observation(id).map_or_else(
            || {
                views::quiet(
                    if state.vigil_refresh_pending() {
                        "Checking retained observation…"
                    } else {
                        "This observation is no longer available."
                    },
                    kit,
                )
            },
            |row| detail(row, kit),
        ));
        return views::scroll(body, "studio-observation-scroll");
    }
    body = body
        .child(
            ActionButton::new("Back to Studio")
                .key(BACK)
                .icon(&icons::CHEVRON_LEFT)
                .on_press_tx(State::close_studio_vigil)
                .build(kit, preferences, None),
        )
        .child(views::task_heading("Vigil observations", kit));
    if let Some(snapshot) = state.watch_snapshot() {
        let total = snapshot.observations.len();
        let page = history.page.min(total.saturating_sub(1) / PAGE);
        if total == 0 {
            body = body.child(views::quiet(
                "No observations retained in this workspace.",
                kit,
            ));
        }
        if total > PAGE {
            let mut controls = rune::row().w_full().flex_wrap().center_y().gap(8.0);
            for (name, next, enabled) in [
                ("Newer", page.saturating_sub(1), page > 0),
                ("Older", page + 1, (page + 1) * PAGE < total),
            ] {
                controls = controls.child(
                    ActionButton::new(name)
                        .key(format!("studio-vigil-{name}"))
                        .disabled(!enabled)
                        .on_press_tx(move |state: &mut State, tx| {
                            if let Some(history) = state.studio_workspace.vigil.as_mut() {
                                history.page = next;
                            }
                            tx.scroll_into_view(BACK);
                        })
                        .build(kit, preferences, None),
                );
            }
            body = body.child(controls.child(views::quiet(
                format!(
                    "{}–{} of {total}",
                    page * PAGE + 1,
                    ((page + 1) * PAGE).min(total)
                ),
                kit,
            )));
        }
        for row in snapshot
            .observations
            .iter()
            .rev()
            .skip(page * PAGE)
            .take(PAGE)
        {
            let id = row.id;
            let key = format!("studio-vigil-record-{id}");
            let line = rune::col()
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .child(views::heading(&row.subject, kit).wrap_anywhere())
                .child(views::quiet(timestamp(row), kit))
                .child(
                    views::line(row.warning.as_ref().unwrap_or(&row.detail), kit).wrap_anywhere(),
                )
                .child(
                    ActionButton::new(format!("View observation {id}"))
                        .key(key.clone())
                        .on_press_tx(move |state: &mut State, tx| {
                            state.open_studio_observation(id, &key, tx);
                        })
                        .build(kit, preferences, None),
                );
            body = body.child(line);
        }
    } else if state.studio_vigil_unavailable() {
        body = body
            .child(views::quiet(
                "Vigil history unavailable. Check the Embedded connection.",
                kit,
            ))
            .child(
                ActionButton::new("Retry")
                    .key("studio-vigil-retry")
                    .on_press(State::refresh_vigil_data)
                    .build(kit, preferences, None),
            );
    } else {
        body = body.child(views::quiet("Loading retained observations…", kit));
    }
    views::scroll(body, "studio-vigil-scroll")
}
