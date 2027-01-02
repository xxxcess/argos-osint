//! The two luminous endpoints open their own source. The center only
//! compares observations that still belong to one authorized series.
use rune::{El, Key, Mods};

use super::{card, product, strip, Panel, Sample};
use crate::discovery::{caption, sky, traversal, Observation, Session};
use crate::theme::hex;

impl<S: 'static> Panel<'_, S> {
    fn endpoint(&self, row: &Observation, width: f32, pinned: bool) -> El {
        // Keep the source opener keys so focus can return from all three inspectors.
        let (key, role, color) = if pinned {
            ("discovery-match-source", "Pinned", product::PINNED)
        } else {
            ("discovery-source", "Selected", sky::FOCUS)
        };
        let tint = hex(color);
        let value = format!("{} {}", traversal::show(row), traversal::unit(row));
        let name = format!("Open {role} source · {} · {value}", row.label);
        let open = self.open;
        let id = row.id.clone();
        let press = id.clone();
        let kit = self.kit;
        let text = |label: String| {
            rune::text(label.clone())
                .font(kit.ty.small_medium)
                .color(kit.c.text_base)
                .max_w(width - 10.)
                .truncate()
                .help_when_truncated(label)
        };
        rune::col()
            .w(width)
            .min_w(0.)
            .center()
            .gap(4.)
            .radius(10.)
            .key(key)
            .role("button")
            .label(name.clone())
            .help(name)
            .focusable(true)
            .focus_ring(1.5, 1., kit.c.border_focus)
            .hover(tint.alpha(0.09))
            .press(tint.alpha(0.16))
            .on_press_tx(move |state: &mut S, tx| open(state, &press, tx))
            .on_key(move |state: &mut S, event, tx| {
                if event.mods != Mods::default()
                    || !(event.key == Key::Enter || matches!(&event.key, Key::Text(s) if s == " "))
                {
                    return false;
                }
                if !tx.key_repeat() {
                    open(state, &id, tx);
                }
                true
            })
            .child(sky::endpoint(width, tint, pinned))
            .child(text(role.to_owned()).color(tint))
            .child(text(row.label.clone()))
            .child(text(value).color(tint))
    }

    pub(super) fn bridge(&self, seed: Sample<'_>, width: f32) -> Option<El> {
        let s = self.session;
        let a = &self.analysis;
        let id = s.pinned.as_ref()?;
        let pin = a.samples.iter().find(|x| &x.row.id == id)?.row;
        let row = match s.inspected.as_ref() {
            Some(key) => a.samples.iter().find(|x| &x.row.id == key)?.row,
            None => seed.row,
        };
        if row.id == pin.id || !traversal::same_series(row, pin) {
            return None;
        }
        let summary = traversal::comparison(row, pin)
            .unwrap_or_else(|| "Reading unavailable · No difference calculated.".into());
        let points = traversal::series(a, row);
        let room = (width - 32.).max(144.);
        let wide = room >= 640.;
        let wing = if wide {
            (room * if s.inlay { 0.18 } else { 0.22 }).min(230.)
        } else {
            room * 0.5
        };
        let center = if wide { room - 2. * wing } else { room };
        let left = self.endpoint(pin, wing, true);
        let right = self.endpoint(row, wing, false);
        let unpin = self.chip("patterns-unpin", "Unpin", false, |s| s.pinned = None);
        let label = if s.inlay { "Collapse" } else { "Expand" };
        let actions = strip()
            .flex_wrap()
            .child(self.caption("COMPARISON"))
            .child(rune::el().grow(1.))
            .child(self.chip("patterns-inlay", label, s.inlay, Session::toggle_inlay))
            .child(unpin);
        let mut panel = card()
            .key("patterns-product")
            .w(center)
            .child(actions)
            .child(self.title(summary))
            .children(caption::focused(a, s).map(|sentence| {
                self.note(sentence.clone())
                    .key("discovery-explanation")
                    .label(sentence)
                    .wrap_anywhere()
            }));
        if points.len() >= 2 {
            panel = panel.child(self.plot(&points, row, center));
        }
        panel = panel.child(self.lenses(row));
        let product = if wide {
            strip().gap(0.).child(left).child(panel).child(right)
        } else {
            rune::col()
                .gap(8.)
                .child(strip().gap(0.).child(left).child(right))
                .child(panel)
        };
        let hint = "Open a source at either end. Choose a mark to change the comparison.";
        Some(
            card()
                .key("patterns-compare")
                .child(self.navigation())
                .child(product::legend(self.kit))
                .child(product)
                .child(self.note(hint)),
        )
    }
}
