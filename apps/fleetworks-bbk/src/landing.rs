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
        self.setup_choice = None;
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

    pub(super) fn configure(&mut self, opponent: Option<bool>, tx: &mut Tx) {
        self.refresh_preferences(true);
        if let Some(bot) = opponent {
            self.setup = Setup::new(bot);
        }
        self.screen = Screen::Setup;
        self.setup_choice = None;
        self.pending = None;
        self.position = None;
        self.drawer = false;
        tx.scroll_to_y("bbk-scroll", 0.);
        tx.focus("unit-0-0", tx.focus_visible());
    }

    pub(super) fn open_suite_destination(&mut self, destination: Destination, _: &mut Tx) {
        let action = match destination {
            Destination::Home => Action::Home,
            Destination::Workstation => Action::Workstation,
            Destination::Vigil => Action::OpenVigil,
            _ => return,
        };
        self.request_suite(Product::Venture, action, None);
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
        .h(if compact { 42. } else { 78. })
        .gap(10.)
        .child(
            rune::icon(&icons::KNIGHT_AVATAR, 26.)
                .color(accent)
                .a11y_hidden(),
        )
        .child(label("BBK", 25., 740.).description("Bombs, Banners & Knights"))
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

pub(super) fn primary(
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
            .min_w(164.)
            .gap(10.)
            .center()
            .self_start()
            .radius(6.)
            .gradient(theme::hex("#FFD990"), theme::hex("#EFB456"))
            .hover(theme::hex("#FFDB8D"))
            .child(shell::glyph(icon, 18., ink))
            .child(label(name, 14., 720.).color(ink)),
        key,
        name,
        action,
    )
}

pub(super) fn secondary(
    key: &str,
    name: &str,
    icon: Glyph,
    action: impl Fn(&mut State, &mut Tx) -> Result<()> + 'static,
) -> El {
    activate(
        row()
            .h(44.)
            .px(14.)
            .gap(10.)
            .center()
            .self_start()
            .radius(8.)
            .fill(theme::hex("#1A2C3A"))
            .border(1., theme::hex("#253D4C"))
            .hover(theme::hex("#273E50"))
            .child(shell::glyph(icon, 16., theme::hex("#D8E1EC")))
            .child(label(name, 14., 700.)),
        key,
        name,
        action,
    )
}

pub(super) fn back() -> El {
    secondary("home", "Back", Glyph::Back, |state, tx| {
        state.home()?;
        tx.scroll_to_y("bbk-scroll", 0.);
        tx.focus(state.home_action_key(), true);
        Ok(())
    })
}

impl State {
    pub(super) fn home_action_key(&self) -> &'static str {
        if self.featured.is_some() {
            "home-resume"
        } else {
            "home-new"
        }
    }
}

fn tile(
    key: &str,
    name: &str,
    detail: &str,
    call_to_action: &str,
    icon: Glyph,
    action: impl Fn(&mut State, &mut Tx) -> Result<()> + 'static,
) -> El {
    let accent = if icon == Glyph::Studio {
        shell::gold()
    } else {
        shell::mint()
    };
    activate(
        col()
            .grow(1.)
            .min_w(0.)
            .padding(16.)
            .gap(7.)
            .radius(16.)
            .fill(theme::hex("#101D29"))
            .border(1., theme::hex("#26404F"))
            .hover(theme::hex("#192A37"))
            .child(
                row()
                    .size(40., 40.)
                    .radius(20.)
                    .center()
                    .fill(theme::hex("#091927"))
                    .border(1., theme::hex("#26404F"))
                    .child(shell::glyph(icon, 20., accent)),
            )
            .child(label(name, 20., 720.).wrap())
            .child(
                label(detail, 13., 450.)
                    .color(theme::hex(theme::TEXT_SECONDARY))
                    .wrap(),
            )
            .child(
                row()
                    .center_y()
                    .gap(6.)
                    .child(label(call_to_action, 14., 720.).color(accent).wrap())
                    .child(rune::el().grow(1.))
                    .child(
                        rune::icon(&icons::CHEVRON_RIGHT, 14.)
                            .color(theme::hex(theme::TEXT_SECONDARY)),
                    ),
            ),
        key,
        name,
        action,
    )
    .description(detail)
}

pub(super) fn view(state: &State, width: f32, height: f32) -> El {
    let compact = width < 680.;
    let hero_height = if compact {
        330.
    } else {
        (height - 345.).clamp(344., 440.)
    };
    let feature = state.featured.as_ref();
    let (kicker, headline, detail) = feature.map_or_else(
        || {
            (
                "BOMBS, BANNERS & KNIGHTS",
                "Classic".to_owned(),
                "Take turns. Make every move count.
Defeat the opposing squad on a 14 × 14 board."
                    .to_owned(),
            )
        },
        |game| {
            let player_1 = if game.bots[0] { "Local AI" } else { "Player 1" };
            let player_2 = if game.bots[1] { "Local AI" } else { "Player 2" };
            (
                "CLASSIC / LOCAL MATCH",
                format!("Turn {}", game.turn),
                format!(
                    "{player_1} vs {player_2}
Your saved match is ready to resume."
                ),
            )
        },
    );
    let actions = if let Some(game) = feature {
        let id = game.id.clone();
        let review = id.clone();
        row()
            .gap(10.)
            .flex_wrap()
            .child(primary(
                "home-resume",
                "Resume match",
                Glyph::Play,
                move |s, tx| {
                    s.show(&id, None, false)?;
                    tx.scroll_to_y("bbk-scroll", 0.);
                    tx.focus("board", true);
                    Ok(())
                },
            ))
            .child(secondary(
                "home-review",
                "View in Studio",
                Glyph::ArrowUpRight,
                move |s, tx| {
                    s.show(&review, None, true)?;
                    tx.scroll_to_y("bbk-scroll", 0.);
                    tx.focus("board", true);
                    Ok(())
                },
            ))
    } else {
        row().child(primary("home-new", "New match", Glyph::Play, |s, tx| {
            s.configure(None, tx);
            Ok(())
        }))
    };
    let margin = if compact { 20. } else { 36. };
    let hero = col()
        .key("bbk-home-cover")
        .size(width, hero_height)
        .radius(18.)
        .clip_rounded(18.)
        .border(1., theme::hex("#2A4350"))
        .child(shell::hero(Glyph::Bbk, width, hero_height).absolute(0., 0.))
        .child(
            col()
                .w_full()
                .h_full()
                .padding(margin)
                .gap(if compact { 12. } else { 16. })
                .child(label(kicker, 12., 720.).color(shell::gold()).wrap())
                .child(label(headline, if compact { 44. } else { 64. }, 760.).role("heading"))
                .child(label(detail, if compact { 15. } else { 18. }, 450.).wrap())
                .child(rune::el().grow(1.))
                .child(actions)
                .child(rune::el().grow(1.))
                .child(
                    row()
                        .self_start()
                        .center_y()
                        .gap(8.)
                        .padding(9.)
                        .radius(8.)
                        .fill(theme::hex("#102632"))
                        .border(1., theme::hex("#264554"))
                        .child(
                            rune::el()
                                .size(7., 7.)
                                .radius(4.)
                                .fill(shell::mint())
                                .a11y_hidden(),
                        )
                        .child(label("Local play · Offline", 13., 690.)),
                ),
        );
    let choices = if width < 465. { col() } else { row() };
    col()
        .key("bbk-home-content")
        .w(width)
        .gap(18.)
        .child(hero)
        .child(
            choices
                .gap(16.)
                .child(tile(
                    "home-opponent",
                    "Local opponent",
                    "Play against the local planner.",
                    "Set up match",
                    Glyph::Bot,
                    |s, tx| {
                        s.configure(Some(true), tx);
                        Ok(())
                    },
                ))
                .child(tile(
                    "home-pass",
                    "Pass and play",
                    "Two players on one device.",
                    "Set up match",
                    Glyph::Workstation,
                    |s, tx| {
                        s.configure(Some(false), tx);
                        Ok(())
                    },
                ))
                .child(tile(
                    "home-history",
                    "Match history",
                    "Review previous turns.",
                    "Review history",
                    Glyph::Studio,
                    |s, tx| {
                        s.history(0, false)?;
                        tx.scroll_to_y("bbk-scroll", 0.);
                        tx.focus("home", true);
                        Ok(())
                    },
                )),
        )
        .child(
            row()
                .gap(6.)
                .flex_wrap()
                .child(
                    label("Classic V4 · 14 × 14 · Noon start", 14., 450.)
                        .color(theme::hex(theme::TEXT_SECONDARY)),
                )
                .child(rune::el().grow(1.))
                .child(
                    label("Moves save automatically.", 14., 450.)
                        .color(theme::hex(theme::TEXT_SECONDARY)),
                ),
        )
}
