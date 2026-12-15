//! Native analytical presentation. The source owns authorization and revision
//! invalidation. A chapter borrows its current selection on each render, so
//! controls, visuals and explanations never cache a second copy of evidence.
pub(crate) mod comparison;
pub(crate) mod evidence_inspector;
pub(crate) mod visual_primitives;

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
