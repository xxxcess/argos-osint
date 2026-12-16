//! Native analytical presentation. The source owns authorization and revision
//! invalidation. A chapter borrows its current selection on each render, so
//! controls, visuals and explanations never cache a second copy of evidence.
pub(crate) mod comparison;
pub(crate) mod evidence_inspector;
pub(crate) mod visual_primitives;

use rune::El;
use rune_kit::Kit;

use crate::theme;

/// One question per step. All numerical claims belong to the underlying view.
pub(crate) fn lesson_heading(question: impl Into<String>, kit: &Kit) -> El {
    rune::col()
        .min_w(0.0)
        .gap(7.0)
        .child(
            rune::text("GUIDED ANALYSIS")
                .font(kit.ty.small_medium)
                .color(theme::hex(theme::ACCENT)),
        )
        .child(
            rune::text(question.into())
                .font(rune::TextStyle {
                    size: 24.0,
                    line_height: 30.0,
                    ..kit.ty.body_medium
                })
                .color(kit.c.text_base)
                .wrap_anywhere()
                .role("heading"),
        )
}

/// A compact position indicator. Large result sets use the fraction alone.
pub(crate) fn dots(index: usize, count: usize, kit: &Kit) -> El {
    if index >= count {
        return rune::el().a11y_hidden();
    }
    let mut position = rune::col().gap(3.0).center();
    if (2..=8).contains(&count) {
        position = position.child(rune::row().gap(7.0).center_y().a11y_hidden().children(
            (0..count).map(|i| {
                let dot = rune::el().size(7.0, 7.0).radius(3.5);
                if index == i {
                    dot.fill(theme::hex(theme::ACCENT))
                } else {
                    dot.border(1.0, kit.c.text_muted)
                }
            }),
        ));
    }
    position.child(
        rune::text(format!("{} / {count}", index + 1))
            .font(kit.ty.small_medium)
            .color(kit.c.text_muted)
            .label(format!("Step {} of {count}", index + 1)),
    )
}

/// A bounded, manually navigated chapter. Never substitute another observation
/// when the selected one disappears.
pub(crate) struct Chapter<'a, T> {
    pub(crate) selected: &'a T,
    pub(crate) index: usize,
    pub(crate) count: usize,
}
impl<'a, T> Chapter<'a, T> {
    pub(crate) fn at(items: &'a [T], index: usize) -> Option<Self> {
        Some(Self {
            selected: items.get(index)?,
            index,
            count: items.len(),
        })
    }
    pub(crate) fn previous(&self) -> Option<usize> {
        self.index.checked_sub(1)
    }
    pub(crate) fn next(&self) -> Option<usize> {
        (self.index + 1 < self.count).then_some(self.index + 1)
    }
    pub(crate) fn progress(&self) -> String {
        format!("{} of {}", self.index + 1, self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::Chapter;
    #[test]
    fn navigation_stops_at_bounds_and_rejects_missing_evidence() {
        let items = ["start", "end"];
        let first = Chapter::at(&items, 0).unwrap();
        assert_eq!(first.previous(), None);
        let last = Chapter::at(&items, first.next().unwrap()).unwrap();
        assert_eq!(*last.selected, "end");
        assert_eq!(last.progress(), "2 of 2");
        assert_eq!(last.next(), None);
        assert_eq!(last.previous(), Some(0));
        assert!(Chapter::at(&items[..1], last.index).is_none());
        assert!(Chapter::at(&items[..0], 0).is_none());
    }
}
