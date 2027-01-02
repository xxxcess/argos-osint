//! Compare observation membership inside one authorized window, never display
//! labels, similarity scores or the number of CSV rows behind an aggregate.

use std::collections::BTreeSet;

use rune::El;

use super::product::PINNED;
use super::{strip, Group, Panel};
use crate::discovery::model::{Analysis, Destination};
use crate::discovery::{sky, Session};
use crate::theme::hex;

fn ids<'a>(group: &Group<'a>) -> BTreeSet<&'a str> {
    group.members.iter().map(|s| s.row.id.as_str()).collect()
}

fn regions<'a>(pin: &Group<'a>, focus: &Group<'a>) -> [Vec<&'a str>; 3] {
    let left = ids(pin);
    let right = ids(focus);
    [
        left.difference(&right).copied().collect(),
        left.intersection(&right).copied().collect(),
        right.difference(&left).copied().collect(),
    ]
}

fn next<'a>(members: &[&'a str], selected: Option<&str>) -> Option<&'a str> {
    let index = members.iter().position(|id| Some(*id) == selected);
    index
        .and_then(|i| members.get(i + 1))
        .or_else(|| members.first())
        .copied()
}

// Following an A-only observation may leave B's neighborhood. Retain only
// B's key and re-resolve both groups on every frame, even after eviction.
fn follow(session: &mut Session, target: &Destination, focus: &str) {
    session.follow(target);
    session.group_pair = Some(focus.to_owned());
}

fn focus_group<'a, 'rows>(a: &'a Analysis<'rows>, s: &Session) -> Option<&'a Group<'rows>> {
    match s.group_pair.as_deref() {
        Some(key) => a.group(key),
        None => a.groups.get(a.active),
    }
}

impl<S: 'static> Panel<'_, S> {
    pub(super) fn overlap(&self) -> Option<El> {
        let a = &self.analysis;
        let s = self.session;
        if a.expired || a.missing_match(s.inspected.as_deref()) {
            return None;
        }
        let Some(pin) = &s.group_pin else {
            if a.count < 2 {
                return None;
            }
            let key = a.groups.get(a.active)?.key.clone();
            let pin = move |s: &mut Session| {
                s.group_pin = Some(key.clone());
                s.group_pair = None;
            };
            return Some(self.chip("patterns-pin-group", "Pin group for overlap", false, pin));
        };
        let clear = self.chip("patterns-clear-group", "Unpin group", false, |s| {
            s.group_pin = None;
            s.group_pair = None;
        });
        let heading = strip().flex_wrap().child(self.caption("OVERLAP"));
        let mut view = rune::col()
            .key("patterns-overlap")
            .role("group")
            .label("Observation overlap")
            .w_full()
            .min_w(0.)
            .gap(5.)
            .child(heading.child(clear));
        let (Some(left), Some(right)) = (a.group(pin), focus_group(a, s)) else {
            let hint = "Group outside this window. Unpin to start again.";
            return Some(view.child(self.note(hint)));
        };
        let name = |role: &str, group: &Group<'_>, color: &str| {
            rune::text(format!("{role} · {}", group.name))
                .font(self.kit.ty.small_medium)
                .color(hex(color))
                .w_full()
                .min_w(0.)
                .wrap_anywhere()
        };
        view = view.child(name("A pinned", left, PINNED));
        if left.key == right.key {
            return Some(view.child(self.note("Choose another group or rare lead for B.")));
        }
        view = view.child(name("B focus", right, sky::FOCUS));
        let mut band = rune::row().w_full().h(4.).a11y_hidden().inert();
        let mut actions = strip().flex_wrap();
        let labels = [
            ("patterns-only-a", "A only", PINNED),
            ("patterns-shared", "Shared", sky::MATCH),
            ("patterns-only-b", "B only", sky::FOCUS),
        ];
        for ((key, title, tint), members) in labels.into_iter().zip(regions(left, right)) {
            let color = hex(tint);
            let count = members.len();
            let label = format!("{title} {count}");
            let Some(id) = next(&members, s.selected_id()) else {
                actions = actions.child(self.note(label));
                continue;
            };
            band = band.child(rune::el().h(4.).grow(count as f32).fill(color));
            let target = a.locate(id)?;
            let group = right.key.clone();
            let button = if s.selected_id() == Some(id) {
                let open = self.open;
                let label = format!("{label} · Open");
                let id = target.id;
                crate::button::<S>(key, &label, self.kit, move |state, tx| open(state, &id, tx))
            } else {
                self.chip(key, &label, false, move |s| follow(s, &target, &group))
            };
            actions = actions.child(button.fill(color.alpha(0.1)).border(1., color.alpha(0.6)));
        }
        let hint = "Select a count to step through its observations in this window.";
        Some(view.child(band).child(actions).child(self.note(hint)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::Observation;

    fn row(id: &str, kind: &str, shared: bool) -> Observation {
        Observation {
            id: id.into(),
            label: "Same label".into(),
            kind: kind.into(),
            identity: shared.then(|| "scope/x".into()),
            ..Observation::default()
        }
    }

    fn readings() -> Vec<Observation> {
        vec![
            row("a", "rain", false),
            row("b", "rain", true),
            row("c", "rain", true),
            row("d", "wind", true),
            row("duplicate", "rain", true),
            row("duplicate", "wind", true),
        ]
    }

    #[test]
    fn overlap_uses_unique_references_and_cycles_inside_each_region() {
        let rows = readings();
        let mut s = Session::default();
        s.choose("id/scope/x".into());
        let a = Analysis::new(&rows, &s.path);
        let left = a.group("kind/rain").unwrap();
        let right = focus_group(&a, &s).unwrap();
        let [only_a, shared, only_b] = regions(left, right);
        assert_eq!(only_a, ["a"]);
        assert_eq!(shared, ["b", "c"]);
        assert_eq!(only_b, ["d"]);
        assert_eq!(next(&shared, Some("b")), Some("c"));
        assert_eq!(next(&shared, Some("c")), Some("b"));
        assert_eq!(next(&only_b, Some("c")), Some("d"));
        assert_eq!(next(&[], None), None);

        s.group_pin = Some(left.key.clone());
        follow(&mut s, &a.locate("a").unwrap(), &right.key);
        let moved = Analysis::new(&rows, &s.path);
        assert_eq!(s.selected_id(), Some("a"));
        assert_eq!(focus_group(&moved, &s).unwrap().key, right.key);
        let evicted = Analysis::new(&rows[..2], &s.path);
        assert!(focus_group(&evicted, &s).is_none());
        s.choose("kind/rain".into());
        assert!(s.group_pair.is_none());
        s.reset_visualization();
        assert!(s.group_pin.is_none());
    }

    #[test]
    fn back_restores_the_other_group_only_while_the_same_pin_is_active() {
        let rows = readings();
        let mut s = Session {
            group_pin: Some("kind/rain".into()),
            ..Session::default()
        };
        let focus = "id/scope/x";
        s.choose(focus.into());
        let a = Analysis::new(&rows, &s.path);
        let only_b = a.locate("d").unwrap();
        follow(&mut s, &a.locate("a").unwrap(), focus);
        follow(&mut s, &only_b, focus);
        s.undo();
        let restored = Analysis::new(&rows, &s.path);
        assert_eq!(s.selected_id(), Some("a"));
        assert_eq!(focus_group(&restored, &s).unwrap().key, focus);

        for pin in [None, Some("kind/wind".to_owned())] {
            let mut branch = s.clone();
            follow(&mut branch, &only_b, focus);
            branch.group_pin = pin.clone();
            branch.group_pair = None;
            branch.undo();
            assert_eq!(branch.group_pin, pin);
            assert!(branch.group_pair.is_none());
        }
    }

    #[test]
    fn native_overlap_follows_both_groups_without_losing_the_pair() {
        fn render(s: &Session, _cx: &mut rune::Cx<Session>) -> El {
            crate::discovery::view::<Session>(
                s,
                readings(),
                960.,
                &crate::theme::kit(),
                |state| Some(state),
                |_, _, _| {},
            )
        }

        let mut session = Session {
            details: true,
            ..Session::default()
        };
        session.choose("kind/rain".into());
        let env = rune::Env {
            system_dark: true,
            scale: 1.,
        };
        let mut rt = rune::Runtime::new(session, render, (960., 2200.), env);
        rt.frame(0.);
        let mut time = 0.;
        for (key, expected) in [
            ("patterns-pin-group", None),
            ("discover-group-0", None),
            ("patterns-shared", Some("b")),
            ("patterns-shared", Some("c")),
            ("patterns-only-a", Some("a")),
            ("patterns-only-b", Some("d")),
            ("patterns-clear-group", Some("d")),
        ] {
            rt.update(|_, tx| {
                tx.scroll_into_view(key.to_owned());
                tx.focus(key.to_owned(), true);
            });
            time += 0.1;
            rt.frame(time);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            time += 0.1;
            rt.frame(time);
            assert_eq!(rt.state.selected_id(), expected, "{key}");
        }
        assert!(rt.state.group_pin.is_none() && rt.state.group_pair.is_none());
    }
}
