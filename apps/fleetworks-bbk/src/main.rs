//! A standalone Classic player. The native window owns all session UI and history.
mod capture;
mod classic_icons;
mod game;
mod landing;
mod neural;
mod sound;
mod store;
mod studio_summary;
mod tactics;
mod tournament;
mod view;

use std::path::Path;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use fleetworks_bbk_contracts::{Cell, Command, Controller, SessionStatus};
use fleetworks_launch::{Action, ActivityOperation, Instance, Intent, Product};
use rune::{App, AppHandle, AppSpec, Key, Tx};

use game::{Input, Setup};
use store::{Position, Store, Summary};

#[derive(PartialEq, Eq)]
enum Screen {
    Home,
    Setup,
    History,
    Live,
    Replay,
}

struct State {
    instance: Option<Instance>,
    handle: Option<AppHandle<Self>>,
    db: Option<Store>,
    error: Option<String>,
    screen: Screen,
    featured: Option<landing::Featured>,
    setup: Setup,
    setup_choice: Option<view::SetupChoice>,
    position: Option<Position>,
    history: Vec<Summary>,
    offset: usize,
    resume_only: bool,
    selected: Option<Cell>,
    observer: Option<String>,
    pending: Option<Command>,
    explain: bool,
    drawer: bool,
    suite_launching: bool,
    suite_error: Option<String>,
    confirm: bool,
    labels: bool,
    reduced_motion: bool,
    sound: sound::Cue,
    audio: bool,
    planner_due: f64,
}

impl State {
    fn empty() -> Self {
        Self {
            instance: None,
            handle: None,
            db: None,
            error: None,
            screen: Screen::Home,
            featured: None,
            setup: Setup::new(false),
            setup_choice: None,
            position: None,
            history: Vec::new(),
            offset: 0,
            resume_only: false,
            selected: None,
            observer: None,
            pending: None,
            explain: false,
            drawer: false,
            suite_launching: false,
            suite_error: None,
            confirm: true,
            labels: true,
            reduced_motion: false,
            sound: sound::Cue::default(),
            audio: false,
            planner_due: 0.0,
        }
    }

    fn open(&mut self) -> Result<()> {
        let instance = self.instance.as_ref().context("Workspace unavailable")?;
        let path = fleetworks_launch::data_dir(Product::Bbk, instance.workspace())?
            .join("classic.sqlite3");
        self.db = Some(
            Store::open(&path)
                .context("Unable to open saves. Keep the original database for recovery.")?,
        );
        self.home()
    }

    fn refresh_preferences(&mut self, setup: bool) {
        if let Some(instance) = &self.instance {
            let prefs = fleetworks_launch::preferences(Product::Bbk, instance.workspace())
                .unwrap_or_default();
            self.reduced_motion = prefs["reduced_motion"].as_bool().unwrap_or(false);
            self.audio = prefs["audio"].as_bool().unwrap_or(true);
            self.confirm = prefs["confirm"].as_bool().unwrap_or(true);
            self.labels = prefs["labels"].as_bool().unwrap_or(true);
            if setup {
                self.setup = Setup::new(prefs["planner"].as_bool().unwrap_or(false));
            }
        }
    }

    fn run(&mut self, action: impl FnOnce(&mut Self) -> Result<()>) {
        self.error = action(self).err().map(|err| format!("{err:#}"));
    }

    fn store(&mut self) -> Result<&mut Store> {
        self.db.as_mut().context("Saves unavailable")
    }

    fn history(&mut self, offset: usize, resume_only: bool) -> Result<()> {
        self.history = self.store()?.history(offset, resume_only)?;
        self.offset = offset;
        self.resume_only = resume_only;
        self.position = None;
        self.screen = Screen::History;
        self.pending = None;
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        let id = self
            .db
            .as_mut()
            .context("Saves unavailable")?
            .start(&self.setup)?;
        self.show(&id, None, false)
    }

    fn show(&mut self, id: &str, revision: Option<u64>, replay: bool) -> Result<()> {
        let mut position = self.store()?.load(id, revision)?;
        if !replay {
            ensure!(
                revision.is_none()
                    && position.frame.state.status != SessionStatus::Finished
                    && position.summary.resumable
                    && position.summary.perspectives == 3
                    && position.frame.state.is_classic(),
                "Read-only recording"
            );
            if position.frame.state.status == SessionStatus::Paused {
                self.store()?
                    .submit(id, position.summary.head, Input::Resume)?;
                position = self.store()?.load(id, None)?;
            }
        }
        self.present(position, replay);
        Ok(())
    }

    fn present(&mut self, position: Position, replay: bool) {
        let id = &position.summary.id;
        let game = &position.frame.state;
        self.selected = None;
        self.pending = None;
        self.explain = false;
        if replay {
            if self.screen != Screen::Replay
                || self.position.as_ref().is_none_or(|p| &p.summary.id != id)
            {
                self.observer = None;
            }
            self.screen = Screen::Replay;
        } else {
            self.observer = game.active_unit.clone();
            self.screen = Screen::Live;
        }
        self.position = Some(position);
    }

    fn handle_intent(&mut self, intent: &Intent, workspace: &str) -> Result<()> {
        // Validate again after queueing, before a paused session can be resumed.
        intent.validate(Product::Bbk, workspace)?;
        match (intent.action, intent.record.as_deref()) {
            (Action::Resume, Some(id)) => self.show(id, None, false),
            (Action::Review | Action::Studio, Some(id)) => self.show(id, None, true),
            (Action::Studio, None) => self.history(0, false),
            (Action::Open, None) => Ok(()),
            _ => anyhow::bail!("Unsupported BBK request"),
        }
    }

    fn submit(&mut self, id: &str, revision: u64, input: Input) -> Result<()> {
        ensure!(
            self.screen == Screen::Live
                && self.position.as_ref().is_some_and(|p| p.summary.id == id),
            "Open a live match before playing"
        );
        if let (Some(instance), Input::Plan) = (&self.instance, &input) {
            instance.report_activity(ActivityOperation::BbkPlanning);
        }
        let authorized = self.planner().is_some_and(|p| {
            p.frame.state.revision == revision
                && self.observer.as_deref() == p.frame.state.active_unit.as_deref()
        });
        let result = self.store()?.submit_recorded(id, revision, input);
        if let Some(instance) = &self.instance {
            instance.report_activity(if result.is_ok() {
                ActivityOperation::BbkCommitted
            } else {
                ActivityOperation::BbkRejected
            });
        }
        if let (true, Some(instance), Some(decision)) = (authorized, &self.instance, result?) {
            instance.report_decision(decision);
        }
        // The final command may have just made this match read-only.
        let latest = self.store()?.load(id, None)?;
        self.present(latest, false);
        if self.audio
            && self.instance.is_some()
            && self
                .position
                .as_ref()
                .is_some_and(|p| p.frame.closed.is_some())
        {
            self.sound.play();
        }
        Ok(())
    }

    fn planner(&self) -> Option<&Position> {
        self.position.as_ref().filter(|p| {
            self.screen == Screen::Live
                && p.frame.state.status == SessionStatus::Active
                && p.frame
                    .state
                    .active()
                    .is_some_and(|u| u.controller == Controller::Autopilot)
        })
    }
}

fn poll(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    state.sound.poll();
    if let Some(instance) = &state.instance {
        tx.wake_after(Duration::from_millis(250));
        if let Some(intent) = instance.poll() {
            if let Some(handle) = &state.handle {
                handle.focus();
            }
            if intent.action != Action::Open {
                let workspace = instance.workspace().to_owned();
                state.run(|s| s.handle_intent(&intent, &workspace));
                if state.error.is_none() {
                    tx.scroll_to_y("bbk-scroll", 0.);
                    tx.focus(
                        if state.position.is_some() {
                            "board"
                        } else {
                            "home"
                        },
                        true,
                    );
                }
            }
            return true;
        }
    }
    if state.error.is_none() && state.instance.is_some() && now >= state.planner_due {
        if let Some(position) = state.planner() {
            let id = position.summary.id.clone();
            let revision = position.summary.head;
            state.planner_due = now + 0.45;
            state.run(|s| s.submit(&id, revision, Input::Plan));
            return true;
        }
    }
    false
}

fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((640.0, 480.0)),
        poll: Some(poll),
        on_key: Some(|s, event, tx| {
            if event.key != Key::Escape || tx.key_repeat() {
                return false;
            }
            if s.suite_error.take().is_some() {
                return true;
            }
            if s.db.is_none() {
                return false;
            }
            if s.error.take().is_some() {
                return true;
            }
            if s.pending.take().is_some() {
                tx.focus("board", true);
            } else if let Some(choice) = s.setup_choice.take() {
                tx.focus(choice.key(), true);
            } else if s.drawer {
                s.drawer = false;
                tx.focus("drawer", true);
            } else if s.screen == Screen::Replay {
                s.run(|s| s.history(s.offset, false));
                tx.scroll_to_y("bbk-scroll", 0.);
                tx.focus("review-0", true);
            } else {
                s.run(State::home);
                tx.scroll_to_y("bbk-scroll", 0.);
                tx.focus(s.home_action_key(), true);
            }
            true
        }),
        ..AppSpec::new(
            "BBK · Bombs, Banners & Knights",
            (1280.0, 800.0),
            State::empty,
            view::render,
        )
    }
}

fn health_check() -> Result<()> {
    let mut store = Store::open(Path::new(":memory:"))?;
    let id = store.start(&Setup::new(false))?;
    let opening = store.load(&id, None)?;
    store.submit(&id, opening.summary.head, Input::Play(Command::EndTurn))?;
    let next = store.load(&id, None)?;
    ensure!(
        next.frame.state.turn == 2 && next.frame.closed.is_some(),
        "Turn commit failed"
    );
    let replay = store.load(&id, Some(opening.summary.head))?;
    ensure!(replay.frame.state == opening.frame.state, "Replay changed");
    let mut setup = Setup::new(false);
    setup.set_pilot(0, 0, game::Pilot::Neural);
    setup.set_pilot(1, 0, game::Pilot::Neural);
    let id = store.start(&setup)?;
    store.submit(&id, 1, Input::Plan)?;
    let turn = store.load(&id, None)?;
    ensure!(
        turn.frame
            .receipt
            .as_deref()
            .is_some_and(|text| text.starts_with("BBK neural net")),
        "Classic neural controller unavailable"
    );
    Ok(())
}

fn main() -> Result<()> {
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--health-check")])
    {
        return health_check();
    }
    if let [option, workspace, offset] = std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        if option == "--benchmark-classic" {
            return tournament::run(workspace.parse()?, offset.parse()?);
        }
        if option == "--studio-summary" {
            return studio_summary::export(workspace, offset.parse()?);
        }
    }
    if let [option, dir] = std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        match option.as_str() {
            "--capture" => return capture::run(Path::new(dir)),
            "--capture-review" => return capture::run_review(Path::new(dir)),
            _ => {}
        }
    }
    let Some(instance) = Instance::start(Product::Bbk)? else {
        return Ok(());
    };
    #[cfg(target_os = "linux")]
    rune::tooling::set_app_id(Product::Bbk.executable());
    let spec = spec();
    let preferred = spec.size;
    let app = App::new(spec)
        .tab_visits_controls(true)
        .on_focus(|s, focused, _| {
            if focused {
                s.refresh_preferences(false);
            }
        });
    let mut state = State::empty();
    state.instance = Some(instance);
    state.handle = Some(app.handle());
    state.run(State::open);
    let app = app.init(move || state);
    fleetworks_ui::run_fitted(app, preferred).map_err(anyhow::Error::msg)
}
