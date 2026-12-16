//! Shared presentation for Evidence and a source-admitted Assistant conversation.

use rune::El;
use rune::Tx;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::icons;
use crate::material;
use crate::ui_components::ActionButton;
use crate::views;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Tab {
    #[default]
    Evidence,
    Assistant,
}

pub(crate) const RETURN_KEY: &str = "analysis-studio-evidence-back";

#[allow(clippy::too_many_arguments)]
pub(crate) fn view(
    back: &str,
    source: El,
    evidence: El,
    assistant: Option<El>,
    tab: Tab,
    close: fn(&mut State, &mut Tx),
    show_evidence: fn(&mut State, &mut Tx),
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    view_with_keys(
        back,
        source,
        evidence,
        assistant,
        tab,
        close,
        show_evidence,
        (RETURN_KEY, "evidence-inspector-evidence"),
        preferences,
        kit,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn view_with_keys(
    back: &str,
    source: El,
    evidence: El,
    assistant: Option<El>,
    tab: Tab,
    close: fn(&mut State, &mut Tx),
    show_evidence: fn(&mut State, &mut Tx),
    keys: (&'static str, &'static str),
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let assistant_visible = tab == Tab::Assistant && assistant.is_some();
    let controls = rune::row()
        .min_w(0.0)
        .gap(6.0)
        .flex_wrap()
        .center_y()
        .child(
            ActionButton::new(back)
                .key(keys.0)
                .icon(&icons::CHEVRON_LEFT)
                .on_press_tx(close)
                .build(kit, preferences, None),
        )
        .children(assistant_visible.then(|| {
            ActionButton::new("Evidence")
                .key(keys.1)
                .icon(&icons::SOURCES)
                .on_press_tx(show_evidence)
                .build(kit, preferences, None)
        }));
    let body = if assistant_visible {
        assistant.expect("visible Assistant was supplied")
    } else {
        views::scroll(evidence, "evidence-inspector-scroll")
    };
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
            .child(body),
        preferences,
    )
}
