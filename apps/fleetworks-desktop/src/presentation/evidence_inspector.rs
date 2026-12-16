//! Present the selected record and its evidence.

use rune::El;
use rune::Tx;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::icons;
use crate::material;
use crate::ui_components::ActionButton;
use crate::views;

pub(crate) const RETURN_KEY: &str = "analysis-studio-evidence-back";

pub(crate) fn view(
    back: &str,
    source: El,
    evidence: El,
    close: fn(&mut State, &mut Tx),
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let controls = rune::row().min_w(0.0).center_y().child(
        ActionButton::new(back)
            .key(RETURN_KEY)
            .icon(&icons::CHEVRON_LEFT)
            .on_press_tx(close)
            .build(kit, preferences, None),
    );
    material::lesson_panel(
        rune::col()
            .key("evidence-inspector")
            .w_full()
            .min_w(0.0)
            .min_h(0.0)
            .gap(8.0)
            .padding(10.0)
            .child(controls)
            .child(source)
            .child(views::scroll(evidence, "evidence-inspector-scroll")),
        preferences,
    )
}
