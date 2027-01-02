//! Linked native visuals. Marks use stable observation keys, never pixel offsets.
use std::ops::Range;

use rune::{El, Key, LineCap, Mods, Shape};
use rune_kit::Kit;

use super::{card, compact, strip, Panel};
use crate::discovery::model::Sample;
use crate::discovery::{sky, traversal, Evidence, Observation, Session};
use crate::theme::hex;

pub(super) const PINNED: &str = "#CB9DF9";

pub(super) fn legend(kit: &Kit) -> El {
    let mut key = strip()
        .key("patterns-legend")
        .role("group")
        .label("Patterns color key")
        .flex_wrap();
    for (color, label) in [
        (sky::FOCUS, "Focus"),
        (sky::TRAIL, "History"),
        (sky::MATCH, "Evidence"),
        (sky::GROUP, "Group"),
        (PINNED, "Pinned"),
    ] {
        let ink = hex(color);
        let swatch = match color {
            sky::FOCUS => rune::el()
                .size(10., 10.)
                .border(1., ink)
                .center()
                .child(rune::el().size(6., 6.).radius(3.).fill(ink)),
            sky::TRAIL => rune::el().size(8., 8.).radius(4.).border(1.5, ink),
            sky::GROUP => {
                let points = vec![[5., 1.], [9., 5.], [5., 9.], [1., 5.]];
                let shape = Shape::new().view_box(10., 10.);
                let diamond = shape.stroke_with(points, true, 2., LineCap::Round, ink);
                rune::canvas(diamond).size(10., 10.)
            }
            PINNED => rune::el().size(10., 4.).radius(1.).fill(ink),
            _ => rune::el().size(7., 7.).radius(1.).fill(ink),
        };
        key = key.child(
            rune::row()
                .center_y()
                .gap(4.)
                .px(3.)
                .child(swatch.inert().a11y_hidden())
                .child(rune::text(label).font(kit.ty.small).color(kit.c.text_base)),
        );
    }
    key
}

fn reading(row: &Observation) -> String {
    if traversal::value(row).is_none() {
        return "Gap · No rate recorded".to_owned();
    }
    format!("{} {}", traversal::show(row), traversal::unit(row))
}

// Center the focus without changing the scale when the user crosses pages.
fn window(count: usize, focus: usize, width: f32) -> Range<usize> {
    let capacity = (((width - 38.) / 27.) as usize).clamp(3, 24).min(count);
    let start = focus.saturating_sub(capacity / 2).min(count - capacity);
    start..start + capacity
}

// Only connect neighboring dated buckets in the same source series.
// A missing bucket or a gap in monitoring is never an interpolated reading.
pub(super) fn connected(left: &Observation, right: &Observation) -> bool {
    let bucket = |row: &Observation| match row.evidence {
        Evidence::Chart {
            line: true,
            position,
            ..
        } => position,
        _ => None,
    };
    traversal::same_series(left, right)
        && matches!((left.at_ms, right.at_ms), (Some(x), Some(y)) if x < y)
        && bucket(left)
            .and_then(|n| n.checked_add(1))
            .is_some_and(|next| Some(next) == bucket(right))
}

impl<S: 'static> Panel<'_, S> {
    fn reference(&self, focus: &Observation) -> El {
        let Some(id) = &self.session.pinned else {
            return self.chip("patterns-pin", "Pin for comparison", false, {
                let id = focus.id.clone();
                move |s| s.pinned = Some(id.clone())
            });
        };
        let clear = self.chip("patterns-unpin", "Unpin", false, |s| s.pinned = None);
        let mut view = rune::col().min_w(0.).gap(5.).key("patterns-compare");
        let Some(pin) = self.analysis.samples.iter().find(|x| &x.row.id == id) else {
            return view
                .child(self.note("Pinned observation outside this window."))
                .child(clear);
        };
        let row = pin.row;
        let note = if row.id == focus.id {
            "Choose another mark on this scale.".to_owned()
        } else {
            traversal::comparison(focus, row).unwrap_or_else(|| {
                "Different series or unavailable measurement. No difference calculated.".to_owned()
            })
        };
        view = view.child(
            strip()
                .flex_wrap()
                .child(
                    rune::text(format!("Pinned · {}", compact(&row.label)))
                        .font(self.kit.ty.small_medium)
                        .color(hex(PINNED)),
                )
                .child(clear),
        );
        view.child(self.note(note))
    }

    pub(super) fn plot(&self, points: &[&Observation], current: &Observation, width: f32) -> El {
        let kit = self.kit;
        let height = if self.session.inlay { 162. } else { 96. };
        let mut panel = rune::col().w_full().gap(5.).key("patterns-plot");
        let (low, high) = points
            .iter()
            .filter_map(|r| traversal::value(r))
            .fold((0_f64, 0_f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        let span = if high > low { high - low } else { 1. };
        let y = |v: f64| ((high - v) / span) as f32 * (height - 10.) + 5.;
        let zero = y(0.);
        let Some(focus) = points.iter().position(|r| r.id == current.id) else {
            return panel.child(self.note("The selection is outside this series."));
        };
        let range = window(points.len(), focus, width);
        let visible = &points[range.clone()];
        let measured = points.iter().filter_map(|r| traversal::value(r)).count();
        let scale = if measured == 0 {
            "No recorded rates".to_owned()
        } else {
            format!("{} · {low} to {high}", traversal::unit(current))
        };
        let start = range.start + 1;
        let title = format!("{scale} · {start}–{} of {}", range.end, points.len());
        panel = panel.child(self.note(title));
        if measured < points.len() {
            let hint = "Hollow ring · Missing rate. Select it to inspect the record.";
            panel = panel.child(self.note(hint).key("patterns-gap-key"));
        }
        let w = ((width - 38.) / visible.len() as f32).clamp(22., 70.);
        let mut marks = strip().gap(0.);
        let cutoff = if self.session.inlay || self.session.pinned.is_some() {
            super::lenses::cutoff(&self.analysis, self.session, current)
        } else {
            None
        };
        let pin = points
            .iter()
            .position(|p| Some(&p.id) == self.session.pinned.as_ref());
        if matches!(current.evidence, Evidence::Chart { line: true, .. }) {
            let length = w * visible.len() as f32;
            let mut line = Shape::new().view_box(length, height);
            for (index, pair) in visible.windows(2).enumerate() {
                if !connected(pair[0], pair[1]) {
                    continue;
                }
                let values = (traversal::value(pair[0]), traversal::value(pair[1]));
                if let (Some(from), Some(to)) = values {
                    let x = w * (index as f32 + 0.5);
                    line = line.line(
                        [x, y(from)],
                        [x + w, y(to)],
                        1.5,
                        LineCap::Round,
                        hex(sky::MATCH),
                    );
                }
            }
            marks = marks.child(
                rune::canvas(line)
                    .absolute(0., 0.)
                    .size(length, height)
                    .a11y_hidden()
                    .inert(),
            );
        }
        for (index, &row) in visible.iter().enumerate() {
            let Some(target) = self.analysis.locate(&row.id) else {
                continue;
            };
            let value = traversal::value(row);
            let active = current.id == row.id;
            let pinned = value.is_some() && Some(&row.id) == self.session.pinned.as_ref();
            let tint = hex(if active {
                sky::FOCUS
            } else if pinned {
                PINNED
            } else {
                sky::MATCH
            });
            let limit = cutoff.filter(|_| value.is_some());
            let below = value.zip(limit).is_some_and(|(v, floor)| v < floor);
            let tint = if below && !active && !pinned {
                tint.alpha(0.35)
            } else {
                tint
            };
            let label = format!(
                "{} · {}{}{}{}",
                row.label,
                reading(row),
                if active { " · selected" } else { "" },
                if pinned { " · pinned" } else { "" },
                if below { " · below threshold" } else { "" }
            );
            let access = self.access;
            let navigate = move |state: &mut S| {
                if let Some(s) = access(state) {
                    if !active {
                        s.follow(&target);
                    }
                }
            };
            let press = std::rc::Rc::new(navigate);
            let run = press.clone();
            let prior = index.saturating_sub(1);
            let next = (index + 1).min(visible.len() - 1);
            let key = format!("patterns-mark-{index}");
            let glyph = if let Some(v) = value {
                let top = y(v);
                if matches!(row.evidence, Evidence::Chart { line: true, .. }) {
                    let radius = if active || pinned { 4. } else { 2.5 };
                    rune::el()
                        .absolute(w * 0.5 - radius, top - radius)
                        .size(radius * 2., radius * 2.)
                        .radius(radius)
                        .fill(tint)
                } else {
                    rune::el()
                        .absolute(w * 0.15, top.min(zero))
                        .size(w * 0.7, (top - zero).abs().max(2.))
                        .radius(2.)
                        .fill(tint)
                }
            } else {
                // A gap has no numeric height, baseline or threshold segment.
                rune::el()
                    .key(format!("patterns-gap-{index}"))
                    .absolute(w * 0.5 - 6., height * 0.5 - 6.)
                    .size(12., 12.)
                    .radius(6.)
                    .border(2., tint)
            };
            let inside = pin.is_some_and(|other| {
                current.at_ms.is_some()
                    && points[other].at_ms.is_some()
                    && (other.min(focus)..=other.max(focus)).contains(&(range.start + index))
            });
            let mark = rune::el()
                .key(key)
                .role("button")
                .label(label.clone())
                .help(label)
                .size(w, height)
                .min_w(w)
                .fill(hex(sky::MATCH).alpha(if inside { 0.08 } else { 0. }))
                .focusable(true)
                .focus_ring(1.5, 1., kit.c.border_focus)
                .hover(kit.c.layer_03)
                .press(kit.c.layer_03)
                .on_press_tx(move |state: &mut S, _| press(state))
                .on_key(move |state: &mut S, event, tx| {
                    if event.mods != Mods::default() {
                        return false;
                    }
                    let step = match &event.key {
                        Key::Left => prior,
                        Key::Right => next,
                        key if *key == Key::Enter || matches!(key, Key::Text(s) if s == " ") => {
                            if !tx.key_repeat() {
                                run(state);
                            }
                            return true;
                        }
                        _ => return false,
                    };
                    let key = format!("patterns-mark-{step}");
                    tx.focus(key.clone(), true);
                    tx.scroll_into_view(key);
                    true
                })
                .children(value.map(|_| {
                    rune::el()
                        .absolute(0., zero)
                        .size(w, 1.)
                        .fill(kit.c.text_muted)
                        .inert()
                }))
                .children(limit.map(|floor| {
                    rune::el()
                        .absolute(0., y(floor))
                        .size(w, 1.5)
                        .fill(hex(sky::FOCUS).alpha(0.70))
                        .inert()
                }))
                .child(glyph.inert());
            marks = marks.child(mark);
        }
        let axis = |row: &Observation| {
            rune::text(row.label.clone())
                .font(kit.ty.small)
                .color(kit.c.text_muted)
                .max_w(w * visible.len() as f32 * 0.47)
                .truncate()
                .help_when_truncated(row.label.clone())
        };
        let ends = rune::row()
            .w(w * visible.len() as f32)
            .child(axis(visible[0]))
            .child(rune::el().grow(1.))
            .child(axis(visible[visible.len() - 1]));
        let detail = format!("{} · {}", current.label, reading(current));
        panel = panel.child(marks).child(ends).child(self.note(detail));
        if visible.len() < points.len() {
            let mut ranges = strip().flex_wrap();
            let before = range.start.saturating_sub(visible.len().div_ceil(2));
            let after = (range.end + visible.len() / 2).min(points.len() - 1);
            for (index, key, label) in [
                (before, "patterns-previous", "Previous range"),
                (after, "patterns-next", "Next range"),
            ] {
                if range.contains(&index) {
                    continue;
                }
                if let Some(target) = self.analysis.locate(&points[index].id) {
                    let open = move |s: &mut Session| s.follow(&target);
                    ranges = ranges.child(self.chip(key, label, false, open));
                }
            }
            panel = panel.child(ranges);
        }
        panel
    }

    pub(super) fn product(&self, seed: Sample<'_>, width: f32, compact: bool) -> El {
        let a = &self.analysis;
        let s = self.session;
        let inspected = s.inspected.as_ref();
        let hit = a.matches.get(a.selection(inspected));
        let selected = hit.filter(|_| inspected.is_some());
        let row = selected.map_or(seed.row, |m| m.sample.row);
        let mut panel = card()
            .key("patterns-product")
            .child(self.title(row.label.clone()));
        if let Some(hit) = selected {
            panel = panel.child(self.source(hit.sample, true));
        }
        if compact {
            panel = panel.child(self.source(seed, false));
        }
        panel = panel.child(self.note(row.detail.clone()));
        if !compact {
            panel = panel.child(self.source(seed, false));
        }
        let points = traversal::series(a, row);
        if points.len() >= 2 {
            panel = panel.child(self.plot(&points, row, width));
        }
        if s.pinned.is_some() || (points.len() >= 2 && traversal::value(row).is_some()) {
            panel = panel.child(self.reference(row));
        }
        if s.inlay || s.pinned.is_some() {
            panel = panel.child(self.lenses(row));
        }
        if let Some(hit) = hit {
            let label = format!(
                "{} → {}   ·   {:.1} pts",
                seed.row.label,
                hit.sample.row.label,
                hit.score * 100.
            );
            panel = panel.child(self.note(label));
            if selected.is_none() {
                panel = panel.child(self.source(hit.sample, true));
            }
            if let Some(target) = a.destination(hit) {
                let follow = move |s: &mut Session| s.follow(&target);
                panel = panel.child(self.chip("discover-follow", "Follow match", false, follow));
            }
        }
        let label = if s.inlay {
            "Return to cloud"
        } else {
            "Expand evidence"
        };
        panel.child(self.chip("patterns-inlay", label, s.inlay, Session::toggle_inlay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_interface_rates_keep_their_own_navigable_mark() {
        use crate::discovery::model::Analysis;

        struct Demo {
            session: Session,
            rows: Vec<Observation>,
        }

        fn visible(rt: &rune::Runtime<Demo>, key: &str) -> bool {
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(key) && !el.exiting)
        }

        fn render(state: &Demo, _cx: &mut rune::Cx<Demo>) -> El {
            crate::discovery::view::<Demo>(
                &state.session,
                state.rows.clone(),
                960.,
                &crate::theme::kit(),
                |s| Some(&mut s.session),
                |_, _, _| {},
            )
        }

        let sample = |id: &str, at, value| Observation {
            id: id.to_owned(),
            label: id.to_owned(),
            kind: "Interface".into(),
            identity: Some("en0".into()),
            at_ms: Some(at),
            value,
            evidence: Evidence::Vigil,
            ..Observation::default()
        };
        let rows = vec![
            sample("after", 30, Some(0.)),
            sample("gap", 20, None),
            sample("before", 10, Some(8.)),
        ];
        let mut session = Session {
            inlay: true,
            ..Session::default()
        };
        let a = Analysis::new(&rows, &session.path);
        let points = traversal::series(&a, &rows[1]);
        assert_eq!(points.len(), 3);
        assert_eq!(reading(points[1]), "Gap · No rate recorded");
        assert_eq!(reading(points[2]), "0.0 B/s");
        session.follow(&a.locate("before").unwrap());
        let env = rune::Env {
            system_dark: true,
            scale: 1.,
        };
        let state = Demo { session, rows };
        let mut rt = rune::Runtime::new(state, render, (960., 1600.), env);
        rt.frame(0.);
        assert!(visible(&rt, "patterns-pin"));
        assert!(visible(&rt, "patterns-gap-key"));
        rt.update(|_, tx| {
            tx.scroll_into_view("patterns-mark-1");
            tx.focus("patterns-mark-1", true);
        });
        rt.frame(0.1);
        rt.key(rune::KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.2);
        assert_eq!(rt.state.session.selected_id(), Some("gap"));
        assert!(visible(&rt, "patterns-mark-2"));
        assert!(!visible(&rt, "patterns-pin"));
        assert!(!visible(&rt, "patterns-threshold"));
        rt.update(|state, _| {
            for row in &mut state.rows {
                row.value = None;
            }
        });
        rt.frame(0.3);
        assert!(visible(&rt, "patterns-plot"));
        assert!(visible(&rt, "patterns-gap-key"));
        assert!(!visible(&rt, "patterns-pin"));
        assert!(!visible(&rt, "patterns-threshold"));
    }

    #[test]
    fn selected_mark_is_visible_in_long_series_at_any_width() {
        for width in [180., 246., 420., 990.] {
            for current in 0..256 {
                let range = window(256, current, width);
                assert!(range.contains(&current));
                assert!(range.end <= 256);
                assert!(range.len() <= 24);
            }
        }
        assert_eq!(window(2, 1, 180.), 0..2);
        assert_eq!(window(256, 255, 246.).end, 256);
    }

    #[test]
    fn dated_line_never_bridges_missing_buckets_or_unrelated_series() {
        let mark = |finding, n| Observation {
            at_ms: Some(n),
            evidence: Evidence::Chart {
                finding,
                section: None,
                unit: "mm".into(),
                line: true,
                position: Some(n),
            },
            ..Observation::default()
        };
        assert!(connected(&mark(0, 1), &mark(0, 2)));
        assert!(!connected(&mark(0, 1), &mark(0, 3)));
        assert!(!connected(&mark(0, 1), &mark(1, 2)));
        assert!(!connected(&mark(0, 2), &mark(0, 1)));
    }
}
