//! The two luminous endpoints open their own source. The center only
//! compares observations that still belong to one authorized series.
use std::rc::Rc;

use rune::{Color, El, Key, Mods, Tx};

use super::{card, product, strip, Panel, Sample};
use crate::discovery::{caption, sky, traversal, Observation, Session};
use crate::theme::hex;

// Attach nearby marks to the nearer endpoint in source order. Each observation
// appears on at most one side. Its position says nothing about causal strength.
fn neighbors<'a>(
    points: &[&'a Observation],
    pin_id: &str,
    focus_id: &str,
) -> [Vec<&'a Observation>; 2] {
    let mut sides = [Vec::new(), Vec::new()];
    let Some(left) = points.iter().position(|row| row.id == pin_id) else {
        return sides;
    };
    let Some(right) = points.iter().position(|row| row.id == focus_id) else {
        return sides;
    };
    let mut slots: Vec<usize> = (0..points.len())
        .filter(|&i| i != left && i != right)
        .collect();
    slots.sort_by_key(|i| i.abs_diff(left).min(i.abs_diff(right)));
    for i in slots {
        let side = usize::from(i.abs_diff(right) < i.abs_diff(left));
        if sides[side].len() < 2 {
            sides[side].push(points[i]);
        }
    }
    sides
}

impl<S: 'static> Panel<'_, S> {
    fn node(
        &self,
        key: &str,
        name: String,
        width: f32,
        tint: Color,
        activate: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        let action = Rc::new(activate);
        let press = action.clone();
        rune::col()
            .w(width)
            .min_w(0.)
            .center()
            .gap(4.)
            .radius(10.)
            .key(key.to_owned())
            .role("button")
            .label(name.clone())
            .help(name)
            .focusable(true)
            .focus_ring(1.5, 1., self.kit.c.border_focus)
            .hover(tint.alpha(0.09))
            .press(tint.alpha(0.16))
            .on_press_tx(move |state: &mut S, tx| press(state, tx))
            .on_key(move |state: &mut S, event, tx| {
                if event.mods != Mods::default()
                    || !(event.key == Key::Enter || matches!(&event.key, Key::Text(s) if s == " "))
                {
                    return false;
                }
                if !tx.key_repeat() {
                    action(state, tx);
                }
                true
            })
    }

    fn endpoint(
        &self,
        row: &Observation,
        width: f32,
        pinned: bool,
        neighbors: &[&Observation],
    ) -> El {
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
        let kit = self.kit;
        let text = |label: String| {
            rune::text(label.clone())
                .font(kit.ty.small_medium)
                .color(kit.c.text_base)
                .max_w(width - 10.)
                .truncate()
                .help_when_truncated(label)
        };
        let source = self.node(key, name, width, tint, move |s, tx| open(s, &id, tx));
        let source = source
            .child(sky::endpoint(width, tint, pinned))
            .child(text(role.to_owned()).color(tint))
            .child(text(row.label.clone()))
            .child(text(value).color(tint));
        let mut side = rune::col().w(width).min_w(0.).child(source);
        let access = self.access;
        for (i, point) in neighbors.iter().enumerate() {
            let Some(target) = self.analysis.locate(&point.id) else {
                continue;
            };
            let key = format!("patterns-neighbor-{}-{i}", usize::from(!pinned));
            let value = traversal::show(point);
            let name = format!("Compare {} · {value} with pinned source", point.label);
            let next = self.node(&key, name, width, hex(sky::MATCH), move |s, _| {
                if let Some(session) = access(s) {
                    session.follow(&target);
                }
            });
            side = side.child(
                next.child(sky::branch(width, pinned == (i == 0)))
                    .child(text(point.label.clone()).color(hex(sky::MATCH))),
            );
        }
        side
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
        let [mut prior, mut next] = neighbors(&points, &pin.id, &row.id);
        if !wide {
            prior.truncate(1);
            next.truncate(1);
        }
        let left = self.endpoint(pin, wing, true, &prior);
        let right = self.endpoint(row, wing, false, &next);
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
        let mut nav = self.navigation();
        for step in traversal::trail(a, s) {
            let index = step.index;
            let key = format!("patterns-history-{index}");
            let label = format!("↶ {}", super::compact(&step.label));
            nav = nav.child(self.chip(&key, &label, false, move |s| s.rewind(index)));
        }
        let hint = "Open either source. Choose a nearby node or mark to compare it with the pin.";
        Some(
            card()
                .key("patterns-compare")
                .child(nav)
                .child(product::legend(self.kit))
                .child(product)
                .child(self.note(hint)),
        )
    }
}
