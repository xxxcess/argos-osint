//! Optional machine-local workstation components. Downloading these packs
//! never starts Embedded or submits an Assistant request.
use fleetworks_ui::button;
use fleetworks_ui::shell;
use rune::{El, Tx};
use rune_kit::Kit;

use crate::app::State;
use crate::views;

#[derive(Default)]
pub(super) enum Packs {
    #[default]
    Idle,
    Installing(String),
    Failed(&'static str),
    Ready,
}

impl Packs {
    pub(super) fn busy(&self) -> bool {
        matches!(self, Self::Installing(_))
    }

    fn can_install(&self) -> bool {
        matches!(self, Self::Idle | Self::Failed(_))
    }

    fn progress(&mut self, message: String) {
        if self.busy() {
            *self = Self::Installing(message);
        }
    }

    fn finish(&mut self, result: Result<(), &'static str>) {
        if self.busy() {
            *self = match result {
                Ok(()) => Self::Ready,
                Err(reason) => Self::Failed(reason),
            };
        }
    }
}

fn pack_remedy(message: &str) -> &'static str {
    super::update_remedy(message).unwrap_or(
        "Venture could not install the packs. Check the connection and release channel, then retry.",
    )
}

impl State {
    pub(crate) fn shows_workstation_pack_review(&self) -> bool {
        !self.venture.bundled
    }

    pub(crate) fn open_workstation_pack_review_from_settings(&mut self, tx: &mut Tx) {
        if !self.shows_workstation_pack_review() || self.has_active_confirmation() {
            return;
        }
        self.close_workstation_settings();
        self.show_applications(tx);
        self.select_venture_tab(super::Tab::Downloads, tx);
        self.review_workstation_packs(tx);
        if !self.venture.review_packs {
            tx.scroll_into_view("venture-packs-status");
        }
    }

    pub(super) fn cancel_pack_review(&mut self, tx: &mut Tx) {
        self.venture.review_packs = false;
        tx.focus("venture-packs", true);
        tx.scroll_into_view("venture-packs");
    }

    fn review_workstation_packs(&mut self, tx: &mut Tx) {
        if !self.venture.packs.can_install() || self.venture.preferences.package_change {
            return;
        }
        self.venture.confirm = None;
        self.venture.review_packs = true;
        tx.focus("venture-packs-cancel", true);
        tx.scroll_into_view("venture-packs-review");
    }

    fn confirm_workstation_packs(&mut self, tx: &mut Tx) {
        if !std::mem::take(&mut self.venture.review_packs)
            || !self.venture.packs.can_install()
            || self.venture.preferences.package_change
        {
            return;
        }
        self.venture.packs = Packs::Installing("Checking trusted releases…".into());
        tx.focus("venture-packs-status", true);
        tx.scroll_into_view("venture-packs-status");
        if self.fixture {
            return;
        }
        let Some((runtime, ui)) = self
            .services
            .as_ref()
            .and_then(|services| Some((services.runtime.clone(), services.ui.get()?.clone())))
        else {
            self.venture.packs.finish(Err(
                "Venture services are unavailable. Restart Venture and retry.",
            ));
            return;
        };
        runtime.spawn_blocking(move || {
            let mut previous = String::new();
            let result = fleetworks_updater::packs::provision(|message: &str| {
                if previous != message {
                    previous = message.to_owned();
                    let progress = previous.clone();
                    ui.update(move |state, _| state.venture.packs.progress(progress));
                }
            })
            .map(|_| ())
            .map_err(|error| pack_remedy(&error.to_string()));
            ui.update(move |state, _| state.venture.packs.finish(result));
        });
    }
}

pub(super) fn panel(state: &State, kit: &Kit) -> El {
    let mut body = rune::col().w_full().min_w(0.0).gap(8.0).child(
        rune::row()
            .center_y()
            .gap(9.0)
            .child(
                shell::glyph(
                    shell::Glyph::Workstation,
                    24.0,
                    shell::Destination::Home.accent(),
                )
                .a11y_hidden(),
            )
            .child(
                rune::text("Embedded & Assistant")
                    .font(rune::TextStyle {
                        size: 22.0,
                        line_height: 27.0,
                        ..kit.ty.body_medium
                    })
                    .color(kit.c.text_base)
                    .wrap(),
            ),
    );
    if state.venture.review_packs {
        return body.child(rune::col().key("venture-packs-review").gap(8.0)
            .child(views::line("Install both workstation packs?",kit))
            .child(views::quiet("This downloads the local analytics backend and Assistant model. The files can be large. Restart Venture after installation, then start Embedded when you’re ready.",kit))
            .child(rune::row().flex_wrap().gap(6.0)
                .child(button::<State>("venture-packs-cancel","Cancel",kit,State::cancel_pack_review))
                .child(button::<State>("venture-packs-install","Install both",kit,State::confirm_workstation_packs))));
    }
    let description = match &state.venture.packs {
        Packs::Idle => "Verified companion, platform worker and model pack.",
        Packs::Installing(progress) => progress.as_str(),
        Packs::Failed(reason) => *reason,
        Packs::Ready => "Packs installed. Restart Venture, then choose Start Embedded Backend when you’re ready.",
    };
    let mut details = rune::col().min_w(0.0).grow(1.0).gap(6.0).child(
        views::quiet(description, kit)
            .wrap_anywhere()
            .key("venture-packs-status")
            .focusable(state.venture.packs.busy())
            .focus_ring(2.0, 2.0, kit.c.border_focus),
    );
    if matches!(state.venture.packs, Packs::Idle) {
        details = details.child(views::quiet(
            "Review requirements and disk usage before enabling local analysis.",
            kit,
        ));
    }
    let mut row = rune::row().gap(12.0).center_y().flex_wrap().child(details);
    if state.venture.packs.can_install() {
        if state.venture.preferences.package_change {
            row = row.child(views::quiet(
                "Waiting for package settings to finish saving…",
                kit,
            ));
        } else {
            let label = if matches!(state.venture.packs, Packs::Failed(_)) {
                "Retry packs"
            } else {
                "Review packs"
            };
            row = row.child(
                super::library::home::action(
                    "venture-packs",
                    label,
                    kit,
                    State::review_workstation_packs,
                )
                .h(45.0)
                .min_w(135.0)
                .center()
                .gap(9.0)
                .px(16.0)
                .radius(10.0)
                .fill(shell::Destination::Home.accent())
                .hover(crate::theme::hex("#e4d8ff"))
                .child(
                    rune::text(label)
                        .font(kit.ty.body_medium)
                        .color(crate::theme::hex("#111528")),
                )
                .child(
                    shell::glyph(
                        shell::Glyph::ArrowUpRight,
                        15.0,
                        crate::theme::hex("#111528"),
                    )
                    .a11y_hidden(),
                ),
            );
        }
    }
    body = body.child(row);
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    #[test]
    fn failures_are_actionable_without_copying_download_diagnostics() {
        assert!(pack_remedy("Install an approved Venture release first")
            .contains("approved Venture release"));
        assert!(pack_remedy("Insufficient free space for both packs").contains("Free disk space"));
        assert!(!pack_remedy("Could not load /private/path").contains("/private/path"));
    }

    #[test]
    fn installation_requires_confirmation_and_failures_allow_retry() {
        let mut state = State::fixture();
        state.fixture_venture("applications");
        let mut rt = Runtime::new(
            state,
            crate::app::view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.set_system_reduced_motion(true);
        for _ in 0..4 {
            rt.frame(0.016);
        }
        assert!(rt.find("venture-packs").is_none());
        let (x, y) = rt.find("venture-downloads").expect("Downloads drawer");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert!(rt.find("venture-packs").is_some());
        rt.update(State::confirm_workstation_packs);
        assert!(matches!(rt.state.venture.packs, Packs::Idle));
        rt.update(State::review_workstation_packs);
        rt.frame(0.016);
        assert!(rt.find("venture-packs-install").is_some());
        rt.update(|s, tx| {
            s.application_key(
                &KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                },
                tx,
            );
        });
        assert!(!rt.state.venture.review_packs);
        assert!(rt.state.venture.open);
        rt.update(State::review_workstation_packs);
        rt.update(State::confirm_workstation_packs);
        assert!(rt.state.venture.packs.busy());
        rt.update(|s, _| s.venture.packs.progress("Verifying".into()));
        rt.update(State::review_workstation_packs);
        assert!(!rt.state.venture.review_packs);
        rt.update(State::confirm_workstation_packs);
        assert!(
            matches!(&rt.state.venture.packs, Packs::Installing(message) if message == "Verifying")
        );
        rt.update(|s, _| s.venture.packs.finish(Err("Unavailable")));
        rt.frame(0.016);
        assert!(rt.accessibility_json().to_string().contains("Retry packs"));
        rt.update(State::review_workstation_packs);
        rt.update(State::confirm_workstation_packs);
        rt.update(|s, _| s.venture.packs.finish(Ok(())));
        rt.update(|s, _| s.venture.packs.progress("Delayed".into()));
        rt.frame(0.016);
        assert!(matches!(rt.state.venture.packs, Packs::Ready));
        assert!(rt
            .accessibility_json()
            .to_string()
            .contains("Restart Venture"));
        assert!(rt.find("venture-packs-install").is_none());
    }
}
