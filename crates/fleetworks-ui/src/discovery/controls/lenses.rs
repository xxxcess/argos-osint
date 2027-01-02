//! Explore one bounded series without changing the ranking or the source filter.
//! Resolve both handles again on each render. No measurements survive a refresh.

use rune::El;

use super::{product, strip, Panel};
use crate::discovery::model::Analysis;
use crate::discovery::{traversal, Evidence, Observation, Session};

fn eligible(row: &Observation) -> bool {
    matches!(
        row.evidence,
        Evidence::Chart { .. } | Evidence::Vigil | Evidence::Present(_)
    )
}

pub(super) fn cutoff(a: &Analysis<'_>, s: &Session, row: &Observation) -> Option<f64> {
    let id = s.threshold.as_ref()?;
    let target = a.samples.iter().find(|x| &x.row.id == id)?.row;
    if !eligible(row) || !traversal::same_series(row, target) {
        return None;
    }
    traversal::value(target)
}

// Unlike the plot, replay can land on an unavailable reading. The operator can
// inspect it and continue in either direction, but cannot pin it as a number.
struct Series<'a> {
    rows: Vec<&'a Observation>,
    focus: usize,
}

impl<'a> Series<'a> {
    fn new(a: &Analysis<'a>, row: &Observation) -> Option<Self> {
        if !eligible(row) {
            return None;
        }
        let mut samples: Vec<_> = a
            .samples
            .iter()
            .filter(|x| traversal::same_series(row, x.row))
            .collect();
        if samples.len() < 2 {
            return None;
        }
        samples.sort_by_key(|x| {
            let position = match x.row.evidence {
                Evidence::Chart { position, .. } => position,
                _ => None,
            };
            (x.row.at_ms, position, x.source_index)
        });
        let focus = samples.iter().position(|x| x.row.id == row.id)?;
        let rows = samples.into_iter().map(|x| x.row).collect();
        Some(Self { rows, focus })
    }

    fn timed(&self) -> bool {
        self.rows
            .windows(2)
            .all(|pair| matches!((pair[0].at_ms, pair[1].at_ms), (Some(x), Some(y)) if x < y))
    }

    fn interval(&self, pin: usize) -> String {
        let span = &self.rows[pin.min(self.focus)..=pin.max(self.focus)];
        let mut measured = 0;
        let mut peak: Option<(f64, &Observation)> = None;
        for &row in span {
            if let Some(value) = traversal::value(row) {
                if peak.is_none_or(|(high, _)| value > high) {
                    peak = Some((value, row));
                }
                measured += 1;
            }
        }
        let count = span.len();
        let mut text = format!("Window · {measured} of {count} records measured");
        if let Some((_, row)) = peak {
            let value = traversal::show(row);
            let unit = traversal::unit(row);
            text.push_str(&format!(" · peak {value} {unit}"));
        }
        if matches!(span[0].evidence, Evidence::Chart { line: true, .. })
            && span.windows(2).any(|p| !product::connected(p[0], p[1]))
        {
            text.push_str(" · Bucket continuity unknown");
        }
        text
    }

    fn next_hit(&self, limit: f64) -> Option<&'a Observation> {
        let n = self.rows.len();
        (1..n)
            .map(|step| self.rows[(self.focus + step) % n])
            .find(|row| traversal::value(row).is_some_and(|v| v >= limit))
    }
}

impl<S: 'static> Panel<'_, S> {
    fn jump(&self, key: &str, label: &str, row: &Observation) -> Option<El> {
        let target = self.analysis.locate(&row.id)?;
        Some(self.chip(key, label, false, move |s| s.follow(&target)))
    }

    fn replay(&self, series: &Series<'_>) -> El {
        let i = series.focus;
        let rows = &series.rows;
        let counter = format!("Replay · {} / {}", i + 1, rows.len());
        let mut steps = strip().flex_wrap().child(self.caption(counter));
        if i > 0 {
            steps = steps.children(self.jump("patterns-earlier", "Earlier", rows[i - 1]));
        }
        if let Some(next) = rows.get(i + 1) {
            steps = steps.children(self.jump("patterns-later", "Later", next));
        }
        let mut view = rune::col().min_w(0.).gap(5.).child(steps);
        if matches!(rows[i].evidence, Evidence::Vigil) {
            view = view.child(self.note("Coverage between recorded samples is unknown."));
        }
        let pin = self.session.pinned.as_ref();
        let Some(index) = rows.iter().position(|r| Some(&r.id) == pin) else {
            return view;
        };
        if traversal::value(rows[index]).is_none() {
            return view;
        }
        if i != index {
            view = view.child(self.note(series.interval(index)));
        }
        let mut shift = strip().flex_wrap();
        let valid = |row: &&Observation| traversal::value(row).is_some();
        let before = rows[..index].iter().copied().rfind(valid);
        let after = rows[index + 1..].iter().copied().find(valid);
        for (key, name, item) in [
            ("patterns-pin-earlier", "Pin earlier", before),
            ("patterns-pin-later", "Pin later", after),
        ] {
            if let Some(item) = item {
                let id = item.id.clone();
                shift = shift.child(self.chip(key, name, false, move |s| {
                    s.pinned = Some(id.clone());
                }));
            }
        }
        view.child(shift)
    }

    fn threshold(&self, series: &Series<'_>, limit: f64) -> El {
        let mut levels: Vec<_> = series
            .rows
            .iter()
            .filter_map(|row| traversal::value(row).map(|v| (v, row.id.as_str())))
            .collect();
        levels.sort_by(|a, b| a.0.total_cmp(&b.0));
        let count = levels.len();
        let hits = levels.iter().filter(|(v, _)| *v >= limit).count();
        let unit = traversal::unit(series.rows[series.focus]);
        let text = format!("≥ {limit} {unit} · {hits} of {count} measured");
        let lower = levels.iter().rfind(|(v, _)| *v < limit);
        let higher = levels.iter().find(|(v, _)| *v > limit);
        let mut bar = strip().flex_wrap();
        for (key, name, level) in [
            ("patterns-lower", "Lower", lower),
            ("patterns-higher", "Higher", higher),
        ] {
            if let Some((_, id)) = level {
                let id = id.to_string();
                bar = bar.child(self.chip(key, name, false, move |s| {
                    s.threshold = Some(id.clone());
                }));
            }
        }
        if let Some(hit) = series.next_hit(limit) {
            bar = bar.children(self.jump("patterns-next-hit", "Next match", hit));
        }
        let clear = self.chip("patterns-clear-threshold", "Clear threshold", false, |s| {
            s.threshold = None;
        });
        rune::col()
            .min_w(0.)
            .gap(5.)
            .child(self.caption(text))
            .child(bar.child(clear))
    }

    pub(super) fn lenses(&self, row: &Observation) -> El {
        let mut view = rune::col().min_w(0.).gap(5.);
        let Some(series) = Series::new(&self.analysis, row) else {
            return view;
        };
        if series.timed() {
            view = view.child(self.replay(&series));
        }
        let measured = traversal::value(row).is_some();
        if !measured {
            view = view.child(self.note("No measurement for this record."));
        }
        if let Some(limit) = cutoff(&self.analysis, self.session, row) {
            view = view.child(self.threshold(&series, limit));
        } else if measured {
            let id = row.id.clone();
            let set = self.chip("patterns-threshold", "Set threshold", false, move |s| {
                s.threshold = Some(id.clone());
            });
            view = view.child(strip().child(set));
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, time: i64, value: Option<f64>) -> Observation {
        Observation {
            id: id.into(),
            label: id.into(),
            kind: "Interface".into(),
            identity: Some("en0".into()),
            at_ms: Some(time),
            value,
            evidence: Evidence::Vigil,
            ..Observation::default()
        }
    }

    fn readings() -> Vec<Observation> {
        let mut other = sample("other", 25, Some(99.));
        other.identity = Some("en1".into());
        vec![
            sample("a", 10, Some(2.)),
            sample("b", 20, None),
            other,
            sample("c", 30, Some(0.)),
            sample("d", 40, Some(2.)),
        ]
    }

    #[test]
    fn replay_excludes_other_interfaces_and_distinguishes_zero_from_unavailable() {
        let mut rows = readings();
        let a = Analysis::new(&rows, &Default::default());
        let series = Series::new(&a, &rows[4]).unwrap();
        assert!(series.timed());
        let summary = "Window · 3 of 4 records measured · peak 2.0 B/s";
        assert_eq!(series.interval(0), summary);
        assert_eq!(series.next_hit(2.).unwrap().id, "a");
        assert!(series.next_hit(3.).is_none());
        rows[1].at_ms = Some(10);
        let a = Analysis::new(&rows, &Default::default());
        assert!(!Series::new(&a, &rows[4]).unwrap().timed());
    }

    #[test]
    fn window_is_inclusive_in_either_direction_without_filling_missing_buckets() {
        let mut rows = readings();
        rows.truncate(2);
        for (row, position) in rows.iter_mut().zip([3, 8]) {
            row.evidence = Evidence::Chart {
                finding: 1,
                section: None,
                unit: "mm".into(),
                line: true,
                position: Some(position),
            };
            row.value = Some(-2.);
        }
        let a = Analysis::new(&rows, &Default::default());
        let forward = Series::new(&a, &rows[1]).unwrap().interval(0);
        let backward = Series::new(&a, &rows[0]).unwrap().interval(1);
        assert_eq!(forward, backward);
        assert!(forward.contains("2 of 2 records measured"));
        assert!(forward.contains("peak -2 mm"));
        assert!(forward.contains("continuity unknown"));
    }

    #[test]
    fn threshold_uses_current_authorized_readings_and_never_lower_bounds() {
        let mut rows = readings();
        let mut session = Session {
            threshold: Some("a".into()),
            ..Session::default()
        };
        let current = |rows: &[Observation]| {
            let a = Analysis::new(rows, &session.path);
            cutoff(&a, &session, rows.last().unwrap())
        };
        assert_eq!(current(&rows), Some(2.));
        assert_eq!(current(&rows[1..]), None);
        rows[0].identity = Some("en1".into());
        assert_eq!(current(&rows), None);
        for row in &mut rows {
            row.evidence = Evidence::DistinctMinimum(3);
        }
        assert_eq!(current(&rows), None);
        session.reset_visualization();
        assert!(session.threshold.is_none());
    }

    #[test]
    fn native_replay_steps_through_missing_values_and_adjusts_both_handles() {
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
            inlay: true,
            pinned: Some("a".into()),
            ..Session::default()
        };
        let rows = readings();
        let a = Analysis::new(&rows, &session.path);
        session.follow(&a.locate("a").unwrap());
        let env = rune::Env {
            system_dark: true,
            scale: 1.,
        };
        let mut rt = rune::Runtime::new(session, render, (960., 1400.), env);
        let mut t = 0.;
        rt.frame(t);
        let mut press = |rt: &mut rune::Runtime<Session>, key: &str| {
            rt.update(|_, tx| {
                tx.scroll_into_view(key.to_owned());
                tx.focus(key.to_owned(), true);
            });
            t += 0.1;
            rt.frame(t);
            let focused = rt
                .elements()
                .iter()
                .any(|e| e.key.as_deref() == Some(key) && e.focused);
            assert!(focused, "expected {key} to receive focus");
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            t += 0.1;
            rt.frame(t);
        };
        press(&mut rt, "patterns-later");
        assert_eq!(rt.state.selected_id(), Some("b"));
        press(&mut rt, "patterns-later");
        assert_eq!(rt.state.selected_id(), Some("c"));
        press(&mut rt, "patterns-pin-later");
        assert_eq!(rt.state.pinned.as_deref(), Some("c"));
        press(&mut rt, "patterns-pin-earlier");
        assert_eq!(rt.state.pinned.as_deref(), Some("a"));
        press(&mut rt, "patterns-threshold");
        press(&mut rt, "patterns-higher");
        press(&mut rt, "patterns-next-hit");
        assert_eq!(rt.state.selected_id(), Some("d"));
        press(&mut rt, "patterns-clear-threshold");
        assert!(rt.state.threshold.is_none());
        press(&mut rt, "patterns-earlier");
        assert_eq!(rt.state.selected_id(), Some("c"));
    }
}
