//! Same-view native review scenes. No workstation, registration, collector,
//! user settings or provider is opened during capture or candidate checks.
use std::path::Path;

use anyhow::{ensure, Result};
use fleetworks_contracts::watch::{Action, Decision, Kind, Observation, Snapshot, WindowReply};
use rune::{App, Env, Runtime};

use super::{spec, view, Screen, WatchState};

fn fixture(screen: Screen) -> WatchState {
    let rows = vec![
        Observation {
            id: 20,
            at_ms: 1_730_000_000_000,
            kind: Kind::File,
            subject: "Exports / weekly report".into(),
            host: Some("example.invalid".into()),
            detail: "File revision with a destination reference".into(),
            ..Default::default()
        },
        Observation {
            id: 21,
            at_ms: 1_730_000_005_000,
            kind: Kind::Request,
            subject: "Catalog sync".into(),
            detail: "A registered tool attempted an HTTP request.".into(),
            host: Some("example.invalid".into()),
            job_id: Some("synthetic-sync".into()),
            warning: Some("Review the destination shared with an earlier file revision.".into()),
            decision: Some(Decision {
                selected: Action::LinkHost,
                ranked: vec![Action::LinkHost, Action::ReviewJob, Action::Wait],
                model: "Synthetic local policy".into(),
                result: "One earlier file revision references this destination.".into(),
                related: vec![20],
                ..Default::default()
            }),
            ..Default::default()
        },
    ];
    WatchState {
        screen,
        selected: (screen != Screen::Current).then_some(21),
        retain_history: true,
        files: true,
        network: true,
        reply: Some(WindowReply {
            maintenance: true,
            owned: false,
            exact: None,
            snapshot: Snapshot {
                status: "Monitoring off".into(),
                observations: rows,
                ..Default::default()
            },
        }),
        ..Default::default()
    }
}

pub fn health_check() -> Result<()> {
    let mut runtime = Runtime::new(
        fixture(Screen::Current),
        view::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    ensure!(
        runtime.find("watch-start").is_some() && runtime.find("watch-stop").is_none(),
        "Vigil did not enter its inactive state"
    );
    let mut offline = Runtime::new(
        WatchState::for_workspace("default")?,
        view::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    offline.frame(0.0);
    ensure!(
        offline.find("watch-venture").is_some()
            && offline.find("watch-start").is_none()
            && offline.state.connection.is_none(),
        "Vigil did not open offline"
    );
    Ok(())
}

pub fn write(directory: &Path) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    for (name, screen) in [
        ("offline", Screen::Current),
        ("current", Screen::Current),
        ("graph", Screen::Graph),
        ("replay", Screen::Replay),
    ] {
        for size in ["640x480", "1280x800"] {
            let stem = directory.join(format!("vigil-{name}-{size}"));
            let state = if name == "offline" {
                WatchState::for_workspace("default")?
            } else {
                fixture(screen)
            };
            App::new(spec())
                .init(move || state)
                .args([
                    "--size".to_owned(),
                    size.to_owned(),
                    "--scale".to_owned(),
                    "1".to_owned(),
                    "--snap".to_owned(),
                    stem.with_extension("png").display().to_string(),
                    "--tree".to_owned(),
                    stem.with_extension("json").display().to_string(),
                ])
                .try_run()
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Confirm;
    use std::time::Instant;

    #[test]
    fn unregistered_window_has_no_session_or_collection_actions() {
        let mut runtime = Runtime::new(
            WatchState::for_workspace("default").unwrap(),
            view::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        for label in [
            "Monitoring is off",
            "Connect through Venture",
            "Return to Venture",
        ] {
            assert!(tree.contains(label));
        }
        for key in [
            "watch-start",
            "watch-retry",
            "watch-confirm",
            "watch-refresh",
            "watch-lookup",
        ] {
            assert!(runtime.find(key).is_none());
        }
        assert!(runtime.state.connection.is_none());
        assert!(runtime.state.reply.is_none());
    }

    #[test]
    fn opening_and_reviewing_recorded_decisions_does_not_start_monitoring() {
        health_check().unwrap();
        let mut rt = Runtime::new(
            fixture(Screen::Current),
            view::view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        let tap = |rt: &mut Runtime<WatchState>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("Missing {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
        };
        tap(&mut rt, "watch-observation-21");
        for key in ["watch-graph", "watch-replay"] {
            tap(&mut rt, key);
            assert_eq!(rt.state.selected, Some(21));
            tap(&mut rt, "watch-back");
            assert!(rt.state.screen == Screen::Investigate);
            assert_eq!(rt.state.selected, Some(21));
        }
        tap(&mut rt, "watch-start");
        assert!(matches!(rt.state.confirmation, Some(Confirm::Scope)));
        assert!(!rt.state.reply.as_ref().unwrap().snapshot.enabled);
    }

    #[test]
    fn shell_controls_and_recent_records_fit_and_restore_keyboard_focus() {
        for (width, height) in [(640.0, 480.0), (1024.0, 640.0)] {
            let mut rt = Runtime::new(
                fixture(Screen::Current),
                view::view,
                (width, height),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            rt.set_system_reduced_motion(true);
            for i in 0..4 {
                rt.frame(i as f64 / 60.0);
            }
            for key in [
                "watch-venture-home",
                "watch-current-view",
                "watch-files",
                "watch-activity-strip",
                "watch-network",
                "watch-tools",
                "watch-studio",
                "watch-settings",
                "watch-start",
                "watch-observation-21",
                "watch-home-studio",
            ] {
                let (x, y) = rt.find(key).unwrap_or_else(|| panic!("Missing {key}"));
                assert!(
                    (0.0..width).contains(&x) && (0.0..height).contains(&y),
                    "{key} outside {width}×{height} at {x},{y}"
                );
            }
            let tree = rt.accessibility_json().to_string();
            for label in [
                "Recent observations",
                "Catalog sync",
                "Start Vigil",
                "Settings",
                "Network",
                "Vigil Studio",
            ] {
                assert!(tree.contains(label), "{label} missing");
            }
            rt.update(|_, tx| tx.focus("watch-observation-21", true));
            rt.frame(0.1);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(0.2);
            assert_eq!(rt.state.selected, Some(21));
            assert!(rt.state.screen == Screen::Investigate);
            rt.update(WatchState::back);
            rt.frame(0.3);
            assert!(rt.state.screen == Screen::Current);
            assert!(rt
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("watch-observation-21") && el.focused));
            assert!(rt.state.confirmation.is_none());
        }
    }

    #[test]
    fn active_session_exposes_only_stop_and_requires_ownership() {
        let mut state = fixture(Screen::Current);
        let reply = state.reply.as_mut().unwrap();
        reply.owned = true;
        reply.snapshot.enabled = true;
        reply.snapshot.status = "Monitoring enabled".into();
        let mut rt = Runtime::new(
            state,
            view::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        assert!(rt.find("watch-stop").is_some());
        assert!(rt.find("watch-start").is_none());
        assert!(rt.accessibility_json().to_string().contains("Observing"));
        rt.update(|s, _| s.reply.as_mut().unwrap().owned = false);
        rt.frame(0.1);
        assert!(rt.find("watch-stop").is_none());
        assert!(rt.find("watch-start").is_none());
    }

    #[test]
    fn revoked_permission_and_disconnect_clear_authority_and_evidence() {
        let mut state = fixture(Screen::Current);
        state.confirmation = Some(Confirm::Scope);
        assert!(state.can_confirm());
        state.retain_history = false;
        assert!(!state.can_confirm());
        state.retain_history = true;
        let mut reply = state.reply.take().unwrap();
        reply.maintenance = false;
        state.accept(Instant::now(), reply);
        assert!(state.confirmation.is_none());
        assert!(!state.can_confirm());
        state.disconnect();
        assert!(state.record(21).is_none());
        assert!(state.failed);
    }

    #[test]
    fn delayed_reply_cannot_restore_expired_evidence_or_consent() {
        let mut state = fixture(Screen::Current);
        state.confirmation = Some(Confirm::Scope);
        let reply = state.reply.take().unwrap();
        state.accept(Instant::now() - crate::MAX_AGE, reply);
        assert!(state.failed);
        assert!(state.record(21).is_none());
        assert!(state.confirmation.is_none());
    }

    #[test]
    fn source_change_revokes_digest_confirmation() {
        let mut state = fixture(Screen::Investigate);
        state.providers = true;
        state.selected = Some(20);
        state.confirmation = Some(Confirm::Lookup {
            id: 20,
            sha256: "a".repeat(64),
        });
        let mut reply = state.reply.take().unwrap();
        reply.snapshot.observations[0].sha256 = Some("b".repeat(64));
        state.accept(Instant::now(), reply);
        assert!(state.confirmation.is_none());
    }
}
