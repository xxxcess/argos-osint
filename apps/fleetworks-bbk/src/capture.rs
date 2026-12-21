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
        return Ok(state);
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
    for scene in ["setup", "noon", "midnight", "result", "history", "replay"] {
        for (w, h) in [(640, 480), (1280, 800)] {
            let file = dir.join(format!("bbk-{scene}-{w}"));
            let mut runtime = Runtime::new(
                fixture(scene)?,
                crate::view::render,
                (w as f32, h as f32),
                Env::new(true, 1.),
            );
            for _ in 0..4 {
                runtime.frame(1. / 60.);
            }
            std::fs::write(
                file.with_extension("json"),
                serde_json::to_vec_pretty(&runtime.accessibility_json())?,
            )?;
            let state = fixture(scene)?;
            App::new(crate::spec())
                .init(move || state)
                .args([
                    "--size".into(),
                    format!("{w}x{h}"),
                    "--scale".into(),
                    "1".into(),
                    "--snap".into(),
                    file.with_extension("png").to_string_lossy().into_owned(),
                    "--at".into(),
                    "0.2".into(),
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
    use crate::Screen;
    use rune::{Key, KeyEvent, Mods};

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
            rt.update(|_, tx| tx.focus("studio", true));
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
