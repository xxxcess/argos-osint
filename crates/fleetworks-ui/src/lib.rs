//! Shared native presentation with no workstation or product runtime dependency.

pub mod chart;
pub mod discovery;
pub mod icons;
pub mod shell;
pub mod theme;
mod window;

pub use window::run_fitted;

use rune::{El, Key, Mods, Tx};
use rune_kit::{Button, Kit};

/// Effective UI preferences after OS accessibility requirements have been applied.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ViewPreferences {
    pub reduced_motion: bool,
    pub reduced_transparency: bool,
    pub matte_fallback: bool,
}

impl ViewPreferences {
    pub fn matte(self) -> bool {
        self.reduced_transparency || self.matte_fallback
    }
}

/// Labelled action with a visible keyboard focus ring. Rune handles Space on pressable elements.
pub fn button<S: 'static>(
    key: &str,
    label: &str,
    kit: &Kit,
    action: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let action = std::rc::Rc::new(action);
    let press = action.clone();
    Button::new(label.to_owned())
        .on_press_tx(move |state: &mut S, tx| press(state, tx))
        .build(kit)
        .key(key.to_owned())
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .on_key(move |state: &mut S, event, tx| {
            if !(event.key == Key::Enter || matches!(&event.key, Key::Text(s) if s == " "))
                || event.mods != Mods::default()
            {
                return false;
            }
            if !tx.key_repeat() {
                action(state, tx);
            }
            true
        })
}
