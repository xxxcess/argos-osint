//! Local home and navigation. Opening a summary never resumes a paused game.
use std::thread;

use anyhow::Result;
use fleetworks_bbk_contracts::{Controller, SessionStatus, Team};
use fleetworks_launch::{Action, Intent, Product};
use fleetworks_ui::{
    icons,
    shell::{self, Destination, Glyph},
    theme,
};
use rune::{col, row, text, El, Key, Mods, Tx};

use crate::{Position, Screen, Setup, State};

pub(super) struct Featured {
    id: String,
    turn: u32,
    bots: [bool; 2],
}

impl Featured {
    fn from_match(position: Position) -> Option<Self> {
        let state = &position.frame.state;
        if !position.summary.resumable
            || position.summary.perspectives != 3
            || !state.is_classic()
            || state.status == SessionStatus::Finished
        {
            return None;
        }
        let bots = Team::BOTH.map(|team| {
            state
                .units
                .iter()
                .filter(|u| u.team == team)
                .all(|u| u.controller == Controller::Autopilot)
        });
        Some(Self {
            id: position.summary.id,
            turn: state.turn,
            bots,
        })
    }
}

impl State {
    pub(super) fn home(&mut self) -> Result<()> {
        self.screen = Screen::Home;
        self.position = None;
        self.pending = None;
        self.drawer = false;
        self.observer = None;
        self.featured = None;
        self.refresh_preferences(true);
        let store = self.store()?;
        if let Some(entry) = store
            .history(0, true)?
            .into_iter()
            .find(|s| s.perspectives == 3)
        {
            self.featured = Featured::from_match(store.load(&entry.id, None)?);
        }
        Ok(())
    }

    fn configure(&mut self, opponent: Option<bool>, tx: &mut Tx) {
        self.refresh_preferences(true);
        if let Some(bot) = opponent {
            self.setup = Setup::new(bot);
        }
        self.screen = Screen::Setup;
        self.pending = None;
        self.position = None;
        self.drawer = false;
        tx.scroll_to_y("bbk-scroll", 0.);
        tx.focus("new", tx.focus_visible());
    }

    pub(super) fn open_suite_destination(&mut self, destination: Destination, _: &mut Tx) {
        let (product, action) = match destination {
            Destination::Home => (Product::Venture, Action::Home),
            Destination::Workstation => (Product::Venture, Action::Workstation),
            Destination::Vigil => (Product::Vigil, Action::Open),
            _ => return,
        };
        self.request_suite(product, action, None);
    }

    fn request_suite(&mut self, product: Product, action: Action, record: Option<String>) {
        if self.suite_launching {
            return;
        }
        let (Some(instance), Some(handle)) = (&self.instance, self.handle.clone()) else {
            self.suite_error = Some("Suite workspace unavailable".into());
            return;
        };
        let intent = match Intent::new(product, instance.workspace(), action, record) {
            Ok(intent) => intent.returning_to(Product::Bbk),
            Err(error) => {
                self.suite_error = Some(format!("{error:#}"));
                return;
            }
        };
        self.suite_error = None;
        self.suite_launching = true;
        // Launch can wait for a verified installation to start its IPC endpoint.
        // Keep Rune input and the offline board responsive in the meantime.
        if let Err(error) = thread::Builder::new()
            .name("bbk-suite-launch".into())
            .spawn(move || {
                let error = fleetworks_launch::launch(intent)
                    .err()
                    .map(|err| format!("{err:#}"));
                handle.update(move |state, _| {
                    state.suite_launching = false;
                    state.suite_error = error;
                });
            })
        {
            self.suite_launching = false;
            self.suite_error = Some(format!("Unable to start a suite request: {error}"));
        }
    }
}

pub(super) fn header(compact: bool) -> El {
    let kit = theme::kit();
    let accent = shell::gold();
    row()
        .key("bbk-header")
        .w_full()
        .center_y()
        .px(if compact { 12. } else { 24. })
        .h(48.)
        .gap(10.)
        .child(shell::avatar(Glyph::Bbk, 32.).a11y_hidden())
        .child(label("Bombs, Banners & Knights", 16., 740.))
        .child(rune::el().grow(1.))
        .child(shell::icon_button::<State>(
            "settings",
            "Settings",
            Glyph::Settings,
            false,
            accent,
            &kit,
            |state, _| {
                state.request_suite(Product::Venture, Action::Settings, Some("bbk".into()));
            },
        ))
}

pub(super) fn game_dock(state: &State) -> El {
    let kit = theme::kit();
    let accent = shell::gold();
    let history = state.screen == Screen::History;
    row()
        .key("bbk-game-dock")
        .w_full()
        .h(48.)
        .center()
        .gap(12.)
        .fill(theme::hex("#121C25"))
        .child(shell::icon_button::<State>(
            "home",
            "BBK home",
            Glyph::Bbk,
            state.screen == Screen::Home,
            accent,
            &kit,
            |s, tx| {
                s.run(State::home);
                tx.scroll_to_y("bbk-scroll", 0.);
            },
        ))
        .child(rune::el().w(1.).h(24.).fill(theme::divider()))
        .child(shell::icon_button::<State>(
            "new",
            "New game",
            Glyph::Plus,
            state.screen == Screen::Setup,
            accent,
            &kit,
            |s, tx| s.configure(None, tx),
        ))
        .child(shell::icon_button::<State>(
            "resume",
            "Resume",
            Glyph::Play,
            history && state.resume_only,
            accent,
            &kit,
            |s, tx| {
                tx.scroll_to_y("bbk-scroll", 0.);
                s.run(|s| s.history(0, true));
            },
        ))
        .child(shell::icon_button::<State>(
            "studio",
            "BBK Studio",
            Glyph::Studio,
            (history && !state.resume_only) || state.screen == Screen::Replay,
            accent,
            &kit,
            |s, tx| {
                tx.scroll_to_y("bbk-scroll", 0.);
                s.run(|s| s.history(0, false));
            },
        ))
}

fn label(value: impl Into<String>, size: f32, weight: f32) -> El {
    text(value)
        .font(rune::TextStyle {
            size,
            weight,
            line_height: size * 1.22,
            ..theme::kit().ty.body
        })
        .color(theme::hex("#F4F9F9"))
}

fn activate(
    el: El,
    key: &str,
    name: &str,
    action: impl Fn(&mut State, &mut Tx) -> Result<()> + 'static,
) -> El {
    let press = std::rc::Rc::new(action);
    let keyboard = press.clone();
    el.key(key.to_owned())
        .role("button")
        .label(name.to_owned())
        .focusable(true)
        .focus_ring(2., 2., theme::hex(theme::ACCENT_HIGHLIGHT))
        .on_press_tx(move |state: &mut State, tx| state.run(|s| press(s, tx)))
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != Mods::default()
                || !(event.key == Key::Enter || matches!(&event.key,Key::Text(s) if s==" "))
            {
                return false;
            }
            if !tx.key_repeat() {
                state.run(|s| keyboard(s, tx));
            }
            true
        })
}

fn primary(
    key: &str,
    name: &str,
    icon: Glyph,
    action: impl Fn(&mut State, &mut Tx) -> Result<()> + 'static,
) -> El {
    let ink = theme::hex("#081317");
    activate(
        row()
            .h(46.)
            .px(21.)
            .min_w(144.)
            .gap(10.)
            .center()
            .self_start()
            .radius(6.)
            .fill(shell::gold())
            .hover(theme::hex("#FFDB8D"))
            .child(shell::glyph(icon, 18., ink))
            .child(label(name, 14., 720.).color(ink)),
        key,
        name,
        action,
    )
}

fn tile(
    key: &str,
    name: &str,
    detail: &str,
    avatar: Glyph,
    compact: bool,
    action: impl Fn(&mut State, &mut Tx) -> Result<()> + 'static,
) -> El {
    let size = if compact { 32. } else { 38. };
    let row = activate(
        row()
            .w_full()
            .h(if compact { 62. } else { 76. })
            .gap(12.)
            .px(6.)
            .center_y()
            .radius(6.)
            .hover(theme::hex("#1B262D"))
            .child(shell::avatar(avatar, size))
            .child(
                col()
                    .min_w(0.)
                    .grow(1.)
                    .gap(3.)
                    .child(label(name, 15., 680.))
                    .child(label(detail, 12., 450.).color(theme::hex(theme::TEXT_SECONDARY))),
            )
            .child(rune::icon(&icons::CHEVRON_RIGHT, 18.).color(theme::hex(theme::TEXT_SECONDARY))),
        key,
        name,
        action,
    )
    .description(detail.to_owned());
    col()
        .w_full()
        .child(row)
        .child(rune::el().w_full().h(1.).fill(theme::divider()))
}

fn players(bots: [bool; 2], compact: bool) -> El {
    let mut players = row().center_y().gap(if compact { 6. } else { 10. });
    for (i, bot) in bots.into_iter().enumerate() {
        if i > 0 {
            players =
                players.child(label("vs", 12., 450.).color(theme::hex(theme::TEXT_SECONDARY)));
        }
        let name = if bot {
            "Local AI".to_owned()
        } else {
            format!("Player {}", i + 1)
        };
        players = players
            .child(shell::avatar(
                if bot { Glyph::Bot } else { Glyph::Operator },
                if compact { 28. } else { 36. },
            ))
            .child(label(name, if compact { 13. } else { 15. }, 650.));
    }
    players
}

pub(super) fn view(state: &State, width: f32, height: f32) -> El {
    let compact = width < 850. || height < 565.;
    let padding = if compact { 0. } else { 12. };
    let gap = if compact { 14. } else { 24. };
    let available = width - padding * 2. - gap;
    let w = (available * 0.61).min(available - 184.).floor();
    let h = (height - if compact { 160. } else { 205. }).clamp(322., (w * 0.82).clamp(345., 560.));
    let feature = state.featured.as_ref();
    let headline = feature.map_or_else(|| "Classic".into(), |game| format!("Turn {}", game.turn));
    let kicker = if feature.is_some() {
        "CLASSIC  ·  LOCAL MATCH"
    } else {
        "BOMBS, BANNERS & KNIGHTS"
    };
    let bots = feature.map_or_else(
        || {
            Team::BOTH.map(|team| {
                state.setup.teams[team.index()]
                    .iter()
                    .all(|entry| entry.autopilot)
            })
        },
        |f| f.bots,
    );
    let action = if let Some(game) = feature {
        let id = game.id.clone();
        primary("home-resume", "Resume", Glyph::Play, move |s, tx| {
            s.show(&id, None, false)?;
            tx.scroll_to_y("bbk-scroll", 0.);
            tx.focus("board", true);
            Ok(())
        })
    } else {
        primary("home-new", "New match", Glyph::Plus, |s, tx| {
            s.configure(None, tx);
            Ok(())
        })
    };
    let size = if compact { 38. } else { 54. };
    let hero = col()
        .key("bbk-home-cover")
        .size(w, h)
        .radius(12.)
        .clip_rounded(12.)
        .child(shell::hero(Glyph::Bbk, w, h).absolute(0., 0.))
        .child(
            col()
                .w_full()
                .h_full()
                .justify_end()
                .padding(if compact { 14. } else { 32. })
                .gap(if compact { 14. } else { 20. })
                .child(
                    col()
                        .gap(7.)
                        .child(
                            text(kicker)
                                .font(rune::TextStyle {
                                    size: 11.,
                                    weight: 720.,
                                    tracking: 1.45,
                                    ..theme::kit().ty.small
                                })
                                .color(shell::gold()),
                        )
                        .child(
                            text(headline)
                                .role("heading")
                                .font(rune::TextStyle {
                                    size,
                                    weight: 760.,
                                    tracking: -1.3,
                                    line_height: size * 1.1,
                                    ..theme::kit().ty.body_medium
                                })
                                .color(theme::hex("#F4F9F9")),
                        ),
                )
                .child(players(bots, compact))
                .child(action),
        );
    let mut play = col()
        .grow(1.)
        .min_w(0.)
        .pt(8.)
        .child(label("Play", 22., 720.).role("heading"))
        .child(rune::el().h(12.))
        .child(tile(
            "home-opponent",
            "Local opponent",
            "New match",
            Glyph::Bot,
            compact,
            |s, tx| {
                s.configure(Some(true), tx);
                Ok(())
            },
        ))
        .child(tile(
            "home-pass",
            "Pass and play",
            "Two players",
            Glyph::Operator,
            compact,
            |s, tx| {
                s.configure(Some(false), tx);
                Ok(())
            },
        ))
        .child(tile(
            "home-history",
            "Match history",
            "Review turns",
            Glyph::Bbk,
            compact,
            |s, tx| {
                s.history(0, false)?;
                tx.scroll_to_y("bbk-scroll", 0.);
                tx.focus("studio", true);
                Ok(())
            },
        ));
    if let Some(game) = feature {
        let id = game.id.clone();
        play = play.child(rune::el().h(22.)).child(primary(
            "home-review",
            "View in Studio",
            Glyph::ArrowUpRight,
            move |s, tx| {
                s.show(&id, None, true)?;
                tx.scroll_to_y("bbk-scroll", 0.);
                tx.focus("board", true);
                Ok(())
            },
        ));
    }
    row()
        .key("bbk-home-content")
        .w_full()
        .px(padding)
        .gap(gap)
        .child(hero)
        .child(play)
}
