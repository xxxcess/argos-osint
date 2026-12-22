//! Read-only Studio projections. The local player owns the save file. Never
//! deserialize gameplay state, commands, receipts or private perspectives here.
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_launch::{self as launch, Product};
use fleetworks_ui::shell::{self, Glyph};
use rune::{El, Tx};
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::{Load, State};
use crate::material::{self, MetalFinish};
use crate::ui_components::ActionButton;
use crate::views;
use crate::workspace_navigation::WorkspaceRoute;

const LIMIT: usize = 20;
const BACK: &str = "studio-bbk-back";

#[derive(Default)]
pub(super) struct History {
    pub(super) open: bool,
    workspace: String,
    authority: u64,
    ticket: Arc<()>,
    offset: usize,
    rows: Load<Vec<Summary>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Summary {
    created: Option<String>,
    turn: u32,
    revision: u64,
    resumable: bool,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u8,
    matches: Vec<Summary>,
}

fn decode(bytes: &[u8]) -> Result<Vec<Summary>> {
    ensure!(bytes.len() <= 4096, "Oversized BBK summary");
    let reply: Reply = serde_json::from_slice(bytes)?;
    ensure!(
        reply.version == 1
            && reply.matches.len() <= LIMIT + 1
            && reply.matches.iter().all(|m| {
                m.created.as_ref().is_none_or(|date| {
                    date.len() == 16
                        && chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M").is_ok()
                })
            }),
        "Invalid BBK summaries"
    );
    Ok(reply.matches)
}

// Hold the install locks through the short-lived read, using the same
// authenticated entry point as a normal launch but no GUI or launch intent.
fn summaries(workspace: &str, offset: usize) -> Result<Vec<Summary>> {
    let _settings = launch::settings_lock(false)?;
    let guard = std::fs::File::create(launch::software(Product::Bbk)?.join("running.lock"))?;
    guard.try_lock_shared()?;
    let package = launch::registry(Product::Bbk)?
        .active
        .context("BBK unavailable")?;
    let path = launch::verified_entry(Product::Bbk, &package)?;
    let mut command = Command::new(path);
    command
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in ["HOME", "XDG_DATA_HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command
        .args(["--studio-summary", workspace, &offset.to_string()])
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                ensure!(status.success(), "BBK history unavailable");
                break;
            }
            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("BBK history read timed out");
            }
        }
    }
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .context("Missing BBK reply")?
        .take(4097)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}

impl State {
    pub(crate) fn studio_bbk_supported(&self) -> bool {
        self.apps_supported()
            || (self.is_local_backend() && !self.connected() && self.registration.context.is_none())
    }

    pub(crate) fn open_studio_bbk(&mut self, tx: &mut Tx) {
        if !self.studio_bbk_supported() {
            return;
        }
        self.load_studio_bbk(0);
        tx.focus(BACK, tx.focus_visible());
        tx.scroll_into_view(BACK);
    }

    fn load_studio_bbk(&mut self, offset: usize) {
        if !self.studio_bbk_supported() {
            return;
        }
        let workspace = self.suite_workspace();
        let authority = self.origin_revision();
        let ticket = Arc::new(());
        self.studio_workspace.bbk = History {
            open: true,
            workspace: workspace.clone(),
            authority,
            ticket: ticket.clone(),
            offset,
            rows: Load::Loading,
        };
        if self.fixture {
            self.studio_workspace.bbk.rows = Load::Ready(vec![
                Summary {
                    created: Some("2026-12-14 14:28".into()),
                    turn: 9,
                    revision: 42,
                    resumable: true,
                },
                Summary {
                    created: Some("2026-12-12 10:04".into()),
                    turn: 17,
                    revision: 86,
                    resumable: false,
                },
            ]);
            return;
        }
        let Some((services, ui)) = self
            .services
            .as_ref()
            .and_then(|services| Some((services, services.ui.get()?.clone())))
        else {
            self.studio_workspace.bbk.rows = Load::Failed("Local history is unavailable.".into());
            return;
        };
        services.runtime.spawn_blocking(move || {
            let result = summaries(&workspace, offset);
            ui.update(move |state, _| {
                if !state.studio_bbk_supported()
                    || state.origin_revision() != authority
                    || state.suite_workspace() != workspace
                    || !Arc::ptr_eq(&ticket, &state.studio_workspace.bbk.ticket)
                {
                    return;
                }
                state.studio_workspace.bbk.rows = match result {
                    Ok(rows) => Load::Ready(rows),
                    Err(_) => {
                        Load::Failed("Install or update BBK to read local match history.".into())
                    }
                };
            });
        });
    }

    pub(crate) fn close_studio_bbk(&mut self, tx: &mut Tx) {
        self.studio_workspace.bbk = History::default();
        tx.scroll_into_view("studio-source-bbk");
        tx.focus("studio-source-bbk", tx.focus_visible());
    }

    #[doc(hidden)]
    pub fn seed_studio_bbk_fixture(&mut self) {
        if !self.seed_analysis_fixture("data-collections") {
            return;
        }
        let mut tx = Tx::default();
        self.open_workspace_route(WorkspaceRoute::Studio, &mut tx);
        self.open_studio_bbk(&mut tx);
    }
}

pub(super) fn view(state: &State, width: f32, preferences: ViewPreferences, kit: &Kit) -> El {
    let history = &state.studio_workspace.bbk;
    let mut body = rune::col()
        .min_w(0.)
        .w_full()
        .gap(12.)
        .child(
            ActionButton::new("Back to Studio")
                .key(BACK)
                .icon(&crate::icons::CHEVRON_LEFT)
                .finish(MetalFinish::ObsidianPill)
                .on_press_tx(State::close_studio_bbk)
                .build(kit, preferences, None)
                .self_start(),
        )
        .child(
            views::task_heading("BBK Studio", kit)
                .key("studio-bbk-data")
                .role("heading"),
        );
    if !state.studio_bbk_supported()
        || history.workspace != state.suite_workspace()
        || history.authority != state.origin_revision()
    {
        return views::scroll(
            body.child(views::quiet(
                "Reopen this source in the current workspace.",
                kit,
            )),
            "studio-bbk-scroll",
        );
    }
    body = body
        .child(views::quiet(
            "Retained matches and exported turn records.",
            kit,
        ))
        .child(super::collection_banner(
            Glyph::Bbk,
            shell::gold(),
            "BBK data collection",
            "Read local match summaries or open an exported Workstation dataset.",
            width,
            preferences,
            kit,
        ));
    let mut matches = rune::col()
        .key("studio-bbk-matches")
        .w_full()
        .gap(10.0)
        .padding(14.0)
        .radius(14.0)
        .child(
            rune::row()
                .w_full()
                .center_y()
                .flex_wrap()
                .gap(10.)
                .child(views::heading("Recent matches", kit).grow(1.0))
                .child(
                    ActionButton::new("Refresh")
                        .key("studio-bbk-refresh")
                        .on_press(|state: &mut State| state.load_studio_bbk(0))
                        .build(kit, preferences, None),
                ),
        )
        .child(views::quiet(
            "Read-only summaries from this workspace. Times are in UTC.",
            kit,
        ));
    match &history.rows {
        Load::Ready(rows) => {
            if rows.is_empty() {
                matches = matches.child(views::quiet("No saved matches on this page.", kit));
            }
            for row in rows.iter().take(LIMIT) {
                let date = row.created.as_deref().unwrap_or("Date unavailable");
                let status = if row.resumable {
                    "In progress"
                } else {
                    "Archived"
                };
                matches = matches.child(
                    rune::row()
                        .w_full()
                        .min_w(0.0)
                        .center_y()
                        .flex_wrap()
                        .gap(10.)
                        .padding(10.0)
                        .radius(9.0)
                        .fill(kit.c.surface_base)
                        .child(shell::glyph(Glyph::Bbk, 26.0, shell::gold()).a11y_hidden())
                        .child(
                            rune::col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(4.0)
                                .child(views::line(date, kit).font(kit.ty.body_medium))
                                .child(views::quiet(
                                    format!(
                                        "Last recorded turn {} · Revision {}",
                                        row.turn, row.revision
                                    ),
                                    kit,
                                )),
                        )
                        .child(views::quiet(status, kit)),
                );
            }
            let mut paging = rune::row().flex_wrap().gap(8.);
            for (label, key, offset) in [
                (
                    "Newer matches",
                    "studio-bbk-newer",
                    history.offset.checked_sub(LIMIT),
                ),
                (
                    "Older matches",
                    "studio-bbk-older",
                    (rows.len() > LIMIT).then_some(history.offset + LIMIT),
                ),
            ] {
                if let Some(offset) = offset {
                    paging = paging.child(
                        ActionButton::new(label)
                            .key(key)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.load_studio_bbk(offset);
                                tx.scroll_into_view("studio-bbk-refresh");
                                tx.focus("studio-bbk-refresh", tx.focus_visible());
                            })
                            .build(kit, preferences, None),
                    );
                }
            }
            matches = matches.child(paging);
        }
        Load::Failed(error) => matches = matches.child(views::quiet(error, kit)),
        _ => matches = matches.child(views::quiet("Reading local matches…", kit)),
    }
    body = body.child(material::glass_panel(matches, preferences));
    if state.analysis_supported() {
        let mut datasets_card = rune::col()
            .w_full()
            .gap(9.0)
            .padding(14.0)
            .radius(14.0)
            .child(views::heading("Workstation datasets", kit));
        if let Load::Ready(datasets) = &state.analysis.datasets {
            let mut links = rune::row().w_full().flex_wrap().gap(8.0);
            for (i, dataset) in datasets.iter().enumerate() {
                let DatasetKey::Bbk { session_id } = &dataset.key else {
                    continue;
                };
                let key = if session_id.is_none() {
                    "studio-bbk-dataset".to_owned()
                } else {
                    format!("studio-bbk-session-{i}")
                };
                let dataset_key = dataset.key.clone();
                links = links.child(
                    ActionButton::new(dataset.title.clone())
                        .key(key)
                        .on_press_tx(move |state: &mut State, tx| {
                            state.studio_workspace.bbk = History::default();
                            state.open_analysis_profile(dataset_key.clone(), tx);
                        })
                        .build(kit, preferences, None),
                );
            }
            datasets_card = datasets_card.child(links);
        }
        body = body.child(material::glass_panel(datasets_card, preferences));
    }
    views::scroll(body, "studio-bbk-scroll")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_unexpected_fields_versions_dates_and_unbounded_player_replies() {
        let row = serde_json::json!({"turn":2,"revision":4,"created":"2026-11-01 03:20","resumable":true});
        let mut page = serde_json::json!({"version":1,"matches":[row]});
        assert_eq!(decode(page.to_string().as_bytes()).unwrap().len(), 1);
        page["version"] = serde_json::json!(2);
        assert!(decode(page.to_string().as_bytes()).is_err());
        page["version"] = serde_json::json!(1);
        page["matches"][0]["state"] = serde_json::json!("private");
        assert!(decode(page.to_string().as_bytes()).is_err());
        page["matches"] = serde_json::json!(vec![row.clone(); LIMIT + 2]);
        assert!(decode(page.to_string().as_bytes()).is_err());
        page["matches"] = serde_json::json!([row]);
        page["matches"][0]["created"] = serde_json::json!("unexpected text");
        assert!(decode(page.to_string().as_bytes()).is_err());
        assert!(decode(&[b' '; 4097]).is_err());
    }
}
