//! Bounded native visuals built from authorized presentation data.

use rune::{Color, El, Key, Mods, Tx};
use rune_kit::Kit;

use crate::State;

pub(crate) const CYAN: &str = "#24DCE3";
pub(crate) const GOLD: &str = "#E5B869";
pub(crate) const SLATE: &str = "#647587";

pub(crate) struct Segment {
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
    pub(crate) count: u64,
    pub(crate) color: Color,
    pub(crate) activate: Option<fn(&mut State, &mut Tx)>,
}

/// A complete mutually exclusive cohort. The caller supplies its scope in the label.
pub(crate) fn proportional_bar(key: &str, cohort: &str, segments: &[Segment], kit: &Kit) -> El {
    let total: u128 = segments
        .iter()
        .map(|segment| u128::from(segment.count))
        .sum();
    let description = segments
        .iter()
        .map(|segment| format!("{} {}", segment.count, segment.label))
        .collect::<Vec<_>>()
        .join(", ");
    let base = rune::row()
        .key(key.to_owned())
        .role("group")
        .label(format!("{cohort}, {total} total"))
        .description(description)
        .w_full()
        .h(10.0)
        .radius(4.0)
        .fill(kit.c.layer_02);
    if total == 0 {
        return base;
    }
    let keys: Vec<_> = segments
        .iter()
        .filter(|segment| segment.count > 0 && segment.activate.is_some())
        .map(|segment| format!("{key}-{}", segment.key))
        .collect();
    base.children(
        segments
            .iter()
            .filter(|segment| segment.count > 0)
            .map(|segment| {
                let segment_key = format!("{key}-{}", segment.key);
                let label = format!("{} · {}", segment.label, segment.count);
                let mark = rune::el()
                    .key(segment_key.clone())
                    .label(label.clone())
                    .help(label)
                    .grow((u128::from(segment.count) as f64 / total as f64) as f32)
                    .min_w(0.0)
                    .h_full()
                    .fill(segment.color);
                let Some(activate) = segment.activate else {
                    return mark;
                };
                let position = keys.iter().position(|key| key == &segment_key).unwrap_or(0);
                let previous = keys[position.saturating_sub(1)].clone();
                let next = keys[(position + 1).min(keys.len() - 1)].clone();
                mark.role("button")
                    .focusable(true)
                    .focus_ring(2.0, 2.0, kit.c.border_focus)
                    .hover(kit.c.border_focus)
                    .on_press_tx(activate)
                    .on_key(move |state: &mut State, event, tx| {
                        if event.mods != Mods::default() {
                            return false;
                        }
                        match &event.key {
                            Key::Left => tx.focus(previous.as_str(), true),
                            Key::Right => tx.focus(next.as_str(), true),
                            Key::Enter if !tx.key_repeat() => activate(state, tx),
                            Key::Enter => {}
                            _ => return false,
                        }
                        true
                    })
            }),
    )
}

/// One part of a known total. Unknown, empty and inconsistent cohorts have no scale.
pub(crate) fn share_bar(
    key: &str,
    cohort: &str,
    labels: [&'static str; 2],
    part: u64,
    total: u64,
    kit: &Kit,
) -> Option<El> {
    let rest = total.checked_sub(part)?;
    if total == 0 {
        return None;
    }
    Some(proportional_bar(
        key,
        cohort,
        &[
            Segment {
                key: "included",
                label: labels[0],
                count: part,
                color: crate::theme::StatusTone::Cyan.fg(),
                activate: None,
            },
            Segment {
                key: "other",
                label: labels[1],
                count: rest,
                color: crate::theme::hex(SLATE),
                activate: None,
            },
        ],
        kit,
    ))
}
