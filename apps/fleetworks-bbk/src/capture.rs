//! Reproducible review scenes never access the user's saves or launch IPC.
use std::path::Path;

use anyhow::Result;
use fleetworks_bbk_contracts::{Command, RosterEntry, Team, UnitKind};
use rune::{App, Env, Runtime};

use crate::game::Input;
use crate::{State, Store};

fn fixture(scene: &str) -> Result<State> {
    let mut state = State::empty();
    state.db = Some(Store::open(Path::new(":memory:"))?);
    if scene == "setup" {
        state.screen = crate::Screen::Setup;
        return Ok(state);
    }
    if scene == "home" {
        state.home()?;
        return Ok(state);
    }
    if scene == "resume" {
        state.setup = crate::Setup::new(true);
    }
    let id = "classic-sample";
    if scene == "result" {
        state.setup.teams =
            [false, false].map(|auto| vec![RosterEntry::new(UnitKind::Bomber, auto)]);
    }
    let opening = state.setup.start(42)?;
    state.store()?.insert(id, &opening)?;
    state.show(id, None, false)?;
    match scene {
        "resume" => state.home()?,
        "result" => finish(&mut state, id, Team::P1)?,
        "history" => state.history(0, false)?,
        "midnight" | "replay" => {
            for revision in 1..=6 {
                state.submit(id, revision, Input::Play(Command::EndTurn))?;
            }
            if scene == "replay" {
                state.show(id, None, true)?;
            }
        }
        _ => {}
    }
    Ok(state)
}

// A repeatable short match. One Bomber repeatedly plants a short fuse on
// the square it enters, taking centre damage until the engine declares the result.
pub(crate) fn finish(state: &mut State, id: &str, team: Team) -> Result<()> {
    for _ in 0..32 {
        let game = &state.position.as_ref().unwrap().frame.state;
        if game.outcome.is_some() {
            return Ok(());
        }
        let revision = game.revision;
        let unit = game.active().unwrap();
        if unit.team == team && unit.ap >= 3 {
            let observation = fleetworks_bbk_engine::perspective::observe(game, &unit.id).unwrap();
            let cell = unit
                .cell
                .neighbors(14)
                .into_iter()
                .find(|cell| {
                    !observation.board.is_structure(*cell) && game.occupant(*cell).is_none()
                })
                .unwrap();
            state.submit(id, revision, Input::Play(Command::PlantBomb { cell }))?;
            state.submit(id, revision + 1, Input::Play(Command::Move { to: cell }))?;
        } else {
            state.submit(id, revision, Input::Play(Command::EndTurn))?;
        }
    }
    anyhow::bail!("Scripted match did not finish")
}

pub fn run(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    for scene in [
        "home", "resume", "setup", "noon", "midnight", "result", "history", "replay",
    ] {
        let mut sizes = vec![(640, 480, 1), (1280, 800, 1), (1440, 844, 1)];
        if scene == "midnight" {
            sizes.push((1364, 1024, 2));
        }
        for (width, height, scale) in sizes {
            capture(dir, scene, width, height, scale, 60)?;
        }
    }
    Ok(())
}

/// Capture the nine Part 05 BBK Classic proposals at their reference viewport sizes.
pub fn run_review(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    capture(dir, "midnight", 640, 480, 1, 5)?;
    for scene in [
        "noon", "midnight", "replay", "result", "setup", "history", "home", "resume",
    ] {
        capture(dir, scene, 1440, 844, 1, 5)?;
    }
    Ok(())
}

fn capture(dir: &Path, scene: &str, width: u32, height: u32, scale: u32, fps: u32) -> Result<()> {
    let file = if scale == 1 {
        dir.join(format!("bbk-{scene}-{width}"))
    } else {
        dir.join(format!("bbk-{scene}-{width}-{scale}x"))
    };
    let scene_state = || -> Result<State> {
        let mut state = fixture(scene)?;
        if scene == "setup" {
            state.setup.set_pilot(0, 0, crate::game::Pilot::Neural);
            state.setup.set_pilot(0, 1, crate::game::Pilot::Planner);
        }
        Ok(state)
    };
    let mut runtime = Runtime::new(
        scene_state()?,
        crate::view::render,
        (width as f32, height as f32),
        Env::new(true, scale as f32),
    );
    for _ in 0..4 {
        runtime.frame(1. / 60.);
    }
    std::fs::write(
        file.with_extension("json"),
        serde_json::to_vec_pretty(&runtime.accessibility_json())?,
    )?;
    let state = scene_state()?;
    App::new(crate::spec())
        .init(move || state)
        .args([
            "--size".into(),
            format!("{width}x{height}"),
            "--scale".into(),
            scale.to_string(),
            "--snap".into(),
            file.with_extension("png").to_string_lossy().into_owned(),
            "--fps".into(),
            fps.to_string(),
            "--at".into(),
            "0.2".into(),
        ])
        .try_run()
        .map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Screen;
    use rune::{Key, KeyEvent, Mods};

    fn click(rt: &mut Runtime<State>, key: &str, size: (f32, f32)) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        for _ in 0..6 {
            rt.frame(1. / 60.);
        }
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("Missing {key}"));
        assert!(
            (0.0..size.0).contains(&x) && (0.0..size.1).contains(&y),
            "{key} outside viewport at {x} {y}"
        );
        assert!(
            rt.elements().iter().any(|element| {
                element.key.as_deref() == Some(key)
                    && (element.visible[0]..element.visible[0] + element.visible[2]).contains(&x)
                    && (element.visible[1]..element.visible[1] + element.visible[3]).contains(&y)
                    && !element.exiting
            }),
            "{key} is clipped at {x} {y}"
        );
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        assert!(rt.state.error.is_none(), "{key}: {:?}", rt.state.error);
    }

    #[test]
    fn home_shortcuts_preserve_setup_and_never_start_a_match_implicitly() -> Result<()> {
        for size in [(640., 480.), (1280., 800.)] {
            let mut rt = Runtime::new(
                fixture("home")?,
                crate::view::render,
                size,
                Env::new(true, 1.),
            );
            for (key, local) in [("home-opponent", true), ("home-pass", false)] {
                click(&mut rt, key, size);
                assert!(rt.state.screen == Screen::Setup);
                assert!(rt.state.setup.teams[0].iter().all(|slot| !slot.autopilot));
                assert!(rt.state.setup.teams[1]
                    .iter()
                    .all(|slot| slot.autopilot == local));
                assert!(rt.state.store()?.history(0, false)?.is_empty());
                click(&mut rt, "home", size);
                assert!(rt.state.screen == Screen::Home);
            }
            click(&mut rt, "home-history", size);
            assert!(rt.state.screen == Screen::History);
            click(&mut rt, "home", size);
            click(&mut rt, "home-new", size);
            assert!(rt.state.screen == Screen::Setup);
        }
        Ok(())
    }

    #[test]
    fn home_review_and_resume_use_the_same_authorized_record() -> Result<()> {
        for size in [(640., 480.), (1280., 800.)] {
            let mut rt = Runtime::new(
                fixture("resume")?,
                crate::view::render,
                size,
                Env::new(true, 1.),
            );
            click(&mut rt, "home-review", size);
            assert!(rt.state.screen == Screen::Replay);
            assert!(rt.find("End turn").is_none());
            click(&mut rt, "home", size);
            click(&mut rt, "home-resume", size);
            assert!(rt.state.screen == Screen::Live);
            let active = rt.state.position.as_ref().unwrap();
            assert_eq!(active.summary.id, "classic-sample");
            assert_eq!(active.summary.head, 1);
        }
        Ok(())
    }

    #[test]
    fn finished_matches_are_never_featured() -> Result<()> {
        let mut state = fixture("result")?;
        state.home()?;
        assert!(state.featured.is_none());
        Ok(())
    }

    #[test]
    fn setup_choices_update_the_selected_slot_without_starting_a_match() -> Result<()> {
        for size in [(640., 480.), (1440., 844.)] {
            let mut rt = Runtime::new(
                fixture("setup")?,
                crate::view::render,
                size,
                Env::new(true, 1.),
            );
            click(&mut rt, "unit-0-0", size);
            click(&mut rt, "select-Banner", size);
            click(&mut rt, "auto-1-0", size);
            click(&mut rt, "select-neural", size);
            assert_eq!(rt.state.setup.pilot(1, 0).label(), "BBK neural net");
            assert_eq!(rt.state.setup.pilot(0, 0).label(), "Human");
            click(&mut rt, "auto-1-0", size);
            click(&mut rt, "select-planner", size);
            assert_eq!(rt.state.setup.pilot(1, 0).label(), "Local planner");
            assert!(rt.state.screen == Screen::Setup);
            assert_eq!(rt.state.setup.teams[0][0].kind, UnitKind::Banner);
            assert!(rt.state.setup.teams[1][0].autopilot);
            assert!(rt.state.setup.teams[1]
                .iter()
                .skip(1)
                .all(|slot| !slot.autopilot));
            assert!(rt.state.store()?.history(0, false)?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn opener_only_offers_a_move_for_a_visible_unoccupied_step() -> Result<()> {
        let size = (1280., 800.);
        let state = fixture("noon")?;
        let position = state.position.as_ref().unwrap();
        let (view, _, _) = position.project(state.observer.as_deref())?;
        let board = view.environment.as_ref().unwrap();
        let unit = view.active().unwrap();
        let actor = unit.id.clone();
        let step = unit
            .cell
            .neighbors(14)
            .into_iter()
            .find(|cell| {
                board.visible_cells.contains(cell)
                    && !board.is_structure(*cell)
                    && view.occupant(*cell).is_none()
            })
            .expect("opening move");
        let hidden = (0..14)
            .flat_map(|y| (0..14).map(move |x| fleetworks_bbk_contracts::Cell::new(x, y)))
            .find(|c| !board.visible_cells.contains(c))
            .unwrap();
        let mut rt = Runtime::new(state, crate::view::render, size, Env::new(true, 1.));
        click(&mut rt, &format!("square-{}-{}", hidden.x, hidden.y), size);
        assert!(rt.state.selected.is_none());
        assert!(!rt
            .elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("Move")));
        // Reproduce the reported target, which is never adjacent to a
        // standard opening Knight, even when a different seed exposes it.
        click(&mut rt, "square-2-10", size);
        assert!(!rt
            .elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("Move")));
        assert!(rt.find("confirm").is_none());
        click(&mut rt, &format!("square-{}-{}", step.x, step.y), size);
        click(&mut rt, "Move", size);
        click(&mut rt, "confirm", size);
        let game = &rt.state.position.as_ref().unwrap().frame.state;
        assert_eq!(game.unit(&actor).unwrap().cell, step);
        assert_eq!(game.revision, view.revision + 1);
        Ok(())
    }

    #[test]
    fn compact_match_keeps_turn_actions_inside_arena() -> Result<()> {
        let size = (640., 480.);
        let mut rt = Runtime::new(
            fixture("noon")?,
            crate::view::render,
            size,
            Env::new(true, 1.),
        );
        for _ in 0..5 {
            rt.frame(1. / 60.);
        }
        let (_, settings) = rt.find("settings").unwrap();
        let (_, details) = rt.find("drawer").unwrap();
        let (x, y) = rt.find("End turn").unwrap();
        assert!(x > 0. && x < size.0 && settings < details && details < y && y < size.1);
        assert!(rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("End turn")
                && (node.visible[1]..node.visible[1] + node.visible[3]).contains(&y)
        }));
        for key in ["square-13-13", "drawer"] {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("Missing {key}"));
            assert!(
                (0.0..size.0).contains(&x) && (0.0..size.1).contains(&y),
                "{key} outside the compact match at {x} {y}",
            );
            assert!(
                rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some(key)
                        && (node.visible[0]..node.visible[0] + node.visible[2]).contains(&x)
                        && (node.visible[1]..node.visible[1] + node.visible[3]).contains(&y)
                        && !node.exiting
                }),
                "{key} is clipped in the compact match"
            );
        }
        Ok(())
    }

    #[test]
    fn standalone_settings_control_keeps_the_live_board() -> Result<()> {
        for size in [(640., 480.), (1280., 800.)] {
            let state = fixture("noon")?;
            let position = state.position.as_ref().unwrap();
            let (view, _, _) = position.project(state.observer.as_deref())?;
            let active = view.active().unwrap().cell;
            let revision = view.revision;
            let mut rt = Runtime::new(state, crate::view::render, size, Env::new(true, 1.));
            click(&mut rt, &format!("square-{}-{}", active.x, active.y), size);
            for key in [
                "suite-product-rail",
                "bbk-context-inbox",
                "bbk-context-assistant",
            ] {
                assert!(rt.find(key).is_none(), "Unexpected {key}");
            }
            let (x, y) = rt.find("settings").unwrap();
            assert!((size.0 - 80.0..size.0).contains(&x) && (0.0..60.0).contains(&y));
            click(&mut rt, "settings", size);
            // Fixtures have no suite instance. The fixture still exercises the
            // production Settings button and its recoverable launch error.
            assert!(rt.state.suite_error.is_some());
            click(&mut rt, "bbk-suite-error-dismiss", size);
            assert!(rt.state.suite_error.is_none());
            assert!(rt.state.screen == Screen::Live);
            assert_eq!(rt.state.selected, Some(active));
            assert_eq!(rt.state.position.as_ref().unwrap().summary.head, revision);
        }
        Ok(())
    }

    #[test]
    fn production_views_accept_pointer_and_keyboard_at_both_sizes() -> Result<()> {
        for size in [(640., 480.), (1280., 800.)] {
            let mut rt = Runtime::new(
                fixture("setup")?,
                crate::view::render,
                size,
                Env::new(true, 1.),
            );
            for _ in 0..5 {
                rt.frame(1. / 60.);
            }
            rt.update(|_, tx| tx.scroll_into_view("start"));
            for _ in 0..40 {
                rt.frame(1. / 60.);
            }
            let (x, y) = rt.find("start").expect("Start button");
            assert!(
                x > 0. && y > 0. && x < size.0 && y < size.1,
                "Offscreen button at {x} {y}"
            );
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..5 {
                rt.frame(1. / 60.);
            }
            assert!(rt.state.screen == Screen::Live);
            assert!(rt.find("board").is_some());
            assert!(rt.state.error.is_none());
            rt.update(|_, tx| tx.focus("board", true));
            rt.frame(1. / 60.);
            rt.key(KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            });
            rt.frame(1. / 60.);
            assert!(rt.state.selected.is_some());
            rt.update(|_, tx| {
                tx.scroll_into_view("studio");
                tx.focus("studio", true);
            });
            rt.frame(1. / 60.);
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            rt.frame(1. / 60.);
            assert!(rt.state.screen == Screen::History);
            rt.update(|_, tx| tx.focus("review-0", true));
            rt.frame(1. / 60.);
            rt.key(KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            });
            rt.frame(1. / 60.);
            assert!(rt.state.screen == Screen::Replay);
            assert!(rt.find("End turn").is_none());
        }
        Ok(())
    }
}
