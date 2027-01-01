//! All actions use source keys. Projected positions never participate in ranking.

use std::rc::Rc;

use rune::{El, Key, Mods, Tx};
use rune_kit::Kit;

use super::model::{Analysis, Group, Hit, Path, Sample};
use super::{sky, Access, Session};
use crate::theme;

const FACETS: [&str; 3] = ["Timing", "Shared ID", "Volume"];

pub(super) struct Panel<'a, S> {
    pub session: &'a Session,
    pub kit: &'a Kit,
    pub access: Access<S>,
    pub open: fn(&mut S, &str, &mut Tx),
    pub analysis: Analysis<'a>,
}

fn card() -> El {
    rune::col()
        .padding(12.)
        .gap(8.)
        .min_w(0.)
        .fill(theme::hex(theme::SURFACE))
        .border(1., theme::hex(theme::BORDER_SUBTLE))
        .radius(14.)
}

fn strip() -> El {
    rune::row().w_full().min_w(0.).gap(5.).center_y()
}

fn compact(text: &str) -> String {
    let mut label: String = text.chars().take(18).collect();
    if label.len() < text.len() {
        label.push('…');
    }
    label
}

impl<S: 'static> Panel<'_, S> {
    fn title(&self, text: impl Into<String>) -> El {
        rune::text(text.into())
            .font(self.kit.ty.ui_medium)
            .color(self.kit.c.text_base)
            .wrap()
    }

    fn note(&self, text: impl Into<String>) -> El {
        rune::text(text.into())
            .font(self.kit.ty.small)
            .color(theme::hex(theme::TEXT_SECONDARY))
            .wrap()
    }

    fn caption(&self, text: impl Into<String>) -> El {
        rune::text(text.into())
            .font(self.kit.ty.small_medium)
            .color(theme::hex(theme::ACCENT))
            .wrap()
    }

    fn chip(
        &self,
        key: &str,
        label: &str,
        selected: bool,
        edit: impl Fn(&mut Session) + 'static,
    ) -> El {
        let access = self.access;
        let action = Rc::new(edit);
        let press = action.clone();
        let kit = self.kit;
        let color = theme::hex(if selected {
            theme::MOLTEN_ACCENT
        } else {
            theme::TEXT_PRIMARY
        });
        rune::row()
            .key(key.to_owned())
            .role("button")
            .label(label.to_owned())
            .help(label.to_owned())
            .h(30.)
            .min_w(0.)
            .px(8.)
            .radius(7.)
            .center_y()
            .fill(color.alpha(if selected { 0.13 } else { 0.04 }))
            .border(1., color.alpha(if selected { 0.7 } else { 0.25 }))
            .focusable(true)
            .focus_ring(1.5, 1., kit.c.border_focus)
            .hover(kit.c.layer_03)
            .press(kit.c.layer_03)
            .on_press_tx(move |state: &mut S, _| {
                if let Some(session) = access(state) {
                    press(session);
                }
            })
            .on_key(move |state: &mut S, event, tx| {
                if !(event.key == Key::Enter || matches!(&event.key, Key::Text(s) if s == " "))
                    || event.mods != Mods::default()
                {
                    return false;
                }
                if !tx.key_repeat() {
                    if let Some(session) = access(state) {
                        action(session);
                    }
                }
                true
            })
            .child(
                rune::text(label.to_owned())
                    .font(kit.ty.small_medium)
                    .color(color)
                    .min_w(0.)
                    .truncate(),
            )
    }

    fn neighborhoods(&self) -> El {
        let a = &self.analysis;
        let s = self.session;
        let path = &s.path;
        let mut panel = card()
            .child(self.caption(format!("DISCOVER   /   {} observations", a.count)))
            .child(self.title("Neighborhoods"))
            .child(
                strip()
                    .child(self.chip("discover-regular", "Recurring", !path.rare, |s| {
                        s.edit(|p| *p = Path::default());
                    }))
                    .child(self.chip("discover-rare", "Rare leads", path.rare, |s| {
                        s.edit(|p| {
                            *p = Path {
                                rare: true,
                                ..Path::default()
                            }
                        });
                    })),
            );
        if path.rare {
            panel = panel.child(
                self.note("One or two observations. Check these leads against their sources."),
            );
        }
        let start = a.active / 6 * 6;
        for (i, group) in a.groups.iter().enumerate().skip(start).take(6) {
            let key = group.key.clone();
            let label = format!("{}   {}", group.members.len(), group.name);
            panel = panel.child(self.chip(
                &format!("discover-group-{i}"),
                &label,
                i == a.active,
                move |s| {
                    s.choose(key.clone());
                },
            ));
        }
        if a.groups.len() > 6 {
            let next = a.groups.get(start + 6).unwrap_or(&a.groups[0]).key.clone();
            let label = format!(
                "More groups   ·   {} / {}",
                start / 6 + 1,
                a.groups.len().div_ceil(6)
            );
            panel = panel.child(self.chip("discover-more", &label, false, move |s| {
                s.choose(next.clone())
            }));
        }
        if a.groups.is_empty() {
            return panel.child(self.note(if path.rare {
                "No rare leads in this window."
            } else {
                "No group has three observations. Check Rare leads."
            }));
        }
        panel = panel.child(self.caption("GUIDE   /   Session only")).child(
            strip()
                .child(self.chip("discover-auto", "Automatic", !path.custom, |s| {
                    s.edit(|p| p.custom = false);
                }))
                .child(
                    self.chip("discover-guide", "Custom path", path.custom, |s| {
                        s.edit(|p| p.custom = true);
                    }),
                ),
        );
        if path.custom {
            panel = self.guidance(panel);
        } else {
            panel = panel.child(self.note("Pick a neighborhood or choose a starting observation. Use Custom path to change what matters."));
        }
        let mut actions = strip();
        if !s.undo.is_empty() {
            actions = actions.child(self.chip("discover-undo", "Undo", false, Session::undo));
        }
        actions = actions.child(self.chip("discover-save", "Save path", false, |s| {
            s.saved = Some(s.path.clone());
        }));
        if s.saved.is_some() {
            actions = actions.child(self.chip("discover-restore", "Restore", false, |s| {
                if let Some(saved) = s.saved.clone() {
                    s.edit(|p| *p = saved);
                }
            }));
        }
        panel.child(actions)
    }

    fn guidance(&self, mut panel: El) -> El {
        let a = &self.analysis;
        let path = &self.session.path;
        panel = panel.child(self.title("Prioritize a trait"));
        for (i, name) in FACETS.iter().enumerate() {
            if a.available[i] {
                let label = format!("{name}    {:.0}%", 100. * a.weights[i]);
                panel = panel.child(self.chip(
                    &format!("discover-weight-{i}"),
                    &label,
                    path.priority == Some(i),
                    move |s| {
                        s.edit(|p| p.priority = (p.priority != Some(i)).then_some(i));
                    },
                ));
            } else {
                panel = panel.child(self.note(format!("{name}   ·   unavailable")));
            }
        }
        if a.available[1] || path.strict {
            panel =
                panel.child(
                    self.chip("discover-strict", "Require shared ID", path.strict, |s| {
                        s.edit(|p| p.strict = !p.strict);
                    }),
                );
        }
        panel
            .child(self.note(format!(
                "{} examples in use. Votes adjust trait weights for this observation.",
                a.feedback
            )))
            .child(self.chip("discover-reset", "Reset guidance", false, |s| {
                s.edit(|p| {
                    p.seed = None;
                    p.priority = None;
                    p.strict = false;
                    p.votes.clear();
                });
            }))
    }

    fn cloud(&self, side: f32) -> El {
        let a = &self.analysis;
        let s = self.session;
        let nodes = a
            .groups
            .iter()
            .skip(a.active / 6 * 6)
            .take(6)
            .map(|g| (g.key.clone(), compact(&g.name)))
            .collect();
        let links = a
            .links(s.inspected.as_ref())
            .map(|m| (m.sample.row.id.clone(), compact(&m.sample.row.label)))
            .collect();
        let mut panel = card()
            .child(self.caption("COGNITIVE STATE"))
            .child(
                strip()
                    .child(
                        self.chip("discover-patterns", "Patterns", !s.activity, |s| {
                            s.activity = false
                        }),
                    )
                    .child(self.chip("discover-activity", "Activity", s.activity, |s| {
                        s.activity = true
                    })),
            )
            .child(rune::row().center().w_full().child(sky::sky(
                side,
                nodes,
                links,
                a.active % 6,
                self.access,
                s,
                self.kit,
            )))
            .child(
                strip()
                    .child(self.chip("discover-out", "−", false, |s| {
                        s.zoom = (s.zoom - 0.15).max(0.75)
                    }))
                    .child(self.chip("discover-in", "+", false, |s| {
                        s.zoom = (s.zoom + 0.15).min(1.5)
                    }))
                    .child(self.chip("discover-isolate", "Isolate", s.isolated, |s| {
                        s.isolated = !s.isolated
                    }))
                    .child(self.chip("discover-fit", "Recenter", false, |s| {
                        s.zoom = 1.;
                        s.turn = 0.;
                        s.isolated = false;
                    })),
            );
        if s.activity {
            panel = panel.child(self.note("Select a stage to follow the retrieval steps."));
        } else {
            panel = panel.child(self.note("Drag to rotate. Links include the selected match and up to two other high-ranking matches."));
        }
        let trace = match s.step {
            0 => format!("Read {} observations within this scope.", a.count),
            1 => format!("Found {} candidates for the automatic path.", a.automatic.len()),
            2 => format!("{} observations belong to the selected group.", a.groups[a.active].members.len()),
            3 => format!("Ranked {} candidates by recorded similarities. A match alone cannot explain the cause.", a.matches.len()),
            _ if s.path.custom => format!("Applied your path with {} active examples.", a.feedback),
            _ => "Automatic ranking gives available traits equal weight.".into(),
        };
        panel
            .child(self.caption(format!("ACTIVE TRACE   /   {} of 5", s.step + 1)))
            .child(self.title(sky::STAGES[s.step]))
            .child(self.note(trace))
            .child(
                strip()
                    .child(self.chip("discover-prev", "Previous", false, |s| {
                        s.step = (s.step + 4) % 5;
                        s.activity = true;
                    }))
                    .child(self.chip("discover-next", "Next step", false, |s| {
                        s.step = (s.step + 1) % 5;
                        s.activity = true;
                    })),
            )
    }

    fn source(&self, sample: Sample<'_>, matched: bool) -> El {
        let (key, label) = if matched {
            ("discovery-match-source", "Open matching source")
        } else {
            ("discovery-source", "Open source")
        };
        let open = self.open;
        let id = sample.row.id.clone();
        crate::button::<S>(key, label, self.kit, move |state, tx| open(state, &id, tx))
    }

    fn records(&self, group: &Group<'_>, seed: Sample<'_>) -> El {
        let count = group.members.len();
        let page = self.session.page.min((count - 1) / 3);
        let mut panel = card()
            .child(self.caption("INVESTIGATE   /   Observations"))
            .child(self.title(group.name.clone()))
            .child(self.note(format!("Starting from {}", seed.row.label)))
            .child(self.note(seed.row.detail.clone()))
            .child(self.source(seed, false))
            .child(self.caption(format!("Choose a starting point   ·   {count}")));
        for (i, member) in group.members.iter().enumerate().skip(page * 3).take(3) {
            let id = member.row.id.clone();
            let group_key = group.key.clone();
            let label = format!("{}   {}", i + 1, member.row.label);
            panel = panel.child(self.chip(
                &format!("discover-seed-{i}"),
                &label,
                id == seed.row.id,
                move |s| {
                    s.edit(|p| {
                        p.custom = true;
                        p.group = Some(group_key.clone());
                        p.seed = Some(id.clone());
                        p.votes.clear();
                    });
                    s.page = page;
                    s.step = 0;
                },
            ));
        }
        if count > 3 {
            let pages = count.div_ceil(3);
            panel = panel.child(self.chip(
                "discover-records",
                &format!("Next records   ·   {} / {pages}", page + 1),
                false,
                move |s| {
                    s.page = (page + 1) % pages;
                },
            ));
        }
        panel
    }

    fn comparison(&self) -> El {
        let a = &self.analysis;
        let old = a.automatic.iter().take(5);
        let new = a.matches.iter().take(5);
        let entered = new
            .clone()
            .filter(|hit| !old.clone().any(|x| hit.sample.row.id == x.sample.row.id))
            .count();
        let left = old
            .filter(|hit| !new.clone().any(|x| hit.sample.row.id == x.sample.row.id))
            .count();
        let mut lists = strip();
        for (label, list) in [("Automatic", &a.automatic), ("Custom path", &a.matches)] {
            let mut column = rune::col()
                .gap(5.)
                .min_w(0.)
                .grow(1.)
                .child(self.title(label));
            for (i, hit) in list.iter().take(5).enumerate() {
                let text = format!("{}   {}", i + 1, hit.sample.row.label);
                column = column.child(
                    rune::text(text.clone())
                        .font(self.kit.ty.small)
                        .color(self.kit.c.text_base)
                        .truncate()
                        .help_when_truncated(text),
                );
            }
            lists = lists.child(column);
        }
        card()
            .child(self.caption(format!(
                "TOP FIVE   /   {entered} entered   ·   {left} left"
            )))
            .child(lists)
    }

    fn vote(&self, hit: &Hit<'_>, seed: Sample<'_>, sign: i8) -> El {
        let (key, label) = if sign == 1 {
            ("discover-positive", "More like this")
        } else {
            ("discover-negative", "Counterexample")
        };
        let s = self.session;
        let anchor = seed.row.id.clone();
        let id = hit.sample.row.id.clone();
        let group = self.analysis.groups[self.analysis.active].key.clone();
        let selected = s.path.custom
            && s.path.voted_seed.as_ref() == Some(&anchor)
            && s.path.votes.get(&id) == Some(&sign);
        self.chip(key, label, selected, move |s| {
            s.edit(|p| {
                if p.voted_seed.as_ref() != Some(&anchor) {
                    p.votes.clear();
                }
                p.group = Some(group.clone());
                p.custom = true;
                p.seed = Some(anchor.clone());
                p.voted_seed = Some(anchor.clone());
                if selected {
                    p.votes.remove(&id);
                } else {
                    p.votes.insert(id.clone(), sign);
                }
            });
            s.inspected = Some(id.clone());
        })
    }

    fn evidence(&self, hit: &Hit<'_>, seed: Sample<'_>) -> El {
        let row = hit.sample.row;
        let family = if seed.row.kind == row.kind {
            "Same kind"
        } else {
            "Different kind"
        };
        let identity = match hit.traits[1] {
            Some(1.) => "Shared ID",
            Some(_) => "Different IDs",
            None => "ID unknown",
        };
        let mut panel = card()
            .child(self.caption("WHY THIS MATCH"))
            .child(self.title(row.label.clone()))
            .child(self.note(row.detail.clone()))
            .child(self.note(format!("{family}   ·   {identity}")));
        if let (Some(now), Some(then)) = (seed.row.at_ms, row.at_ms) {
            panel = panel.child(self.note(format!("{} ms earlier", now.abs_diff(then))));
        }
        if let (Some(x), Some(y), Some(_)) = (seed.gap, hit.sample.gap, hit.traits[0]) {
            panel = panel.child(self.note(format!("Previous gaps   ·   {x} vs {y} ms")));
        }
        if let (Some(x), Some(y), Some(_)) = (seed.row.value, row.value, hit.traits[2]) {
            panel = panel.child(self.note(format!("Values   ·   {x:.3} vs {y:.3}")));
        }
        let mut reasons = Vec::new();
        for (i, value) in hit.traits.iter().enumerate() {
            if let Some(v) = value {
                reasons.push(format!(
                    "{} +{:.1}",
                    FACETS[i],
                    self.analysis.weights[i] * v * 75.
                ));
            }
        }
        if seed.row.kind == row.kind {
            reasons.insert(0, "Kind +25".to_owned());
        }
        panel = panel
            .child(self.note(reasons.join("   ·   ")))
            .child(self.note("Points measure similarity. Missing fields add no points."))
            .child(self.source(hit.sample, true));
        if hit.traits.iter().flatten().count() > 0
            && self.analysis.available.iter().filter(|&&x| x).count() > 1
        {
            panel = panel
                .child(self.vote(hit, seed, 1))
                .child(self.vote(hit, seed, -1));
        }
        panel
    }

    fn investigation(&self, seed: Sample<'_>) -> El {
        let a = &self.analysis;
        let s = self.session;
        let count = a.matches.len();
        let heading = if seed.row.at_ms.is_some() {
            "Earlier matches"
        } else {
            "Similar observations · Undated"
        };
        let mut panel = card().child(self.title(format!("{heading}   ·   {count}")));
        if count == 0 {
            return panel.child(self.note(if s.path.custom && s.path.strict {
                "No eligible shared ID. Relax the ID requirement or choose a new starting point."
            } else {
                "No comparable evidence in this window. Choose another observation."
            }));
        }
        let index = a.selection(s.inspected.as_ref());
        let page = index / 5;
        for (i, hit) in a.matches.iter().enumerate().skip(page * 5).take(5) {
            let id = hit.sample.row.id.clone();
            let label = format!(
                "{}   ·   {:.1} pts    {}",
                i + 1,
                hit.score * 100.,
                hit.sample.row.label
            );
            panel = panel.child(self.chip(
                &format!("discover-hit-{i}"),
                &label,
                index == i,
                move |s| s.inspect(id.clone()),
            ));
        }
        if count > 5 {
            let pages = count.div_ceil(5);
            let next = a.matches[((page + 1) % pages) * 5].sample.row.id.clone();
            panel = panel.child(self.chip(
                "discover-matches",
                &format!("Next matches   ·   {} / {pages}", page + 1),
                false,
                move |s| s.inspect(next.clone()),
            ));
        }
        rune::col()
            .gap(8.)
            .min_w(0.)
            .child(panel)
            .child(self.evidence(&a.matches[index], seed))
    }

    pub(super) fn render(&self, width: f32) -> El {
        let a = &self.analysis;
        let body = rune::col()
            .key("guided-discovery")
            .w_full()
            .min_w(0.)
            .gap(10.);
        if a.expired {
            return body.child(
                card()
                    .child(self.title("Selection outside this window"))
                    .child(self.note("The group or starting point is no longer available."))
                    .child(
                        self.chip("discover-restart", "Choose a new group", false, |s| {
                            s.edit(|p| *p = Path::default());
                        }),
                    ),
            );
        }
        let Some(seed) = a.seed else {
            return if a.count == 0 {
                body.child(
                    self.note("No observations with unique source references in this scope."),
                )
            } else {
                body.child(self.neighborhoods())
            };
        };
        let wide = width >= 895.;
        let medium = width >= 610.;
        let side = if wide {
            width - 566.
        } else if medium {
            width - 282.
        } else {
            width - 32.
        };
        let guide = self.neighborhoods();
        let mut center = rune::col()
            .gap(8.)
            .min_w(0.)
            .child(self.cloud(side.clamp(180., 480.)));
        if self.session.path.custom {
            center = center.child(self.comparison());
        }
        let right = rune::col()
            .gap(8.)
            .min_w(0.)
            .child(self.records(&a.groups[a.active], seed))
            .child(self.investigation(seed));
        if medium {
            let row = rune::row()
                .w_full()
                .gap(10.)
                .child(guide.w(232.))
                .child(center.grow(1.));
            if wide {
                body.child(row.child(right.w(278.)))
            } else {
                body.child(row).child(right)
            }
        } else {
            body.child(guide).child(center).child(right)
        }
    }
}
