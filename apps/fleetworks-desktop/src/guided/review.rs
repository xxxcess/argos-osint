//! Read-only guided views. Only the owning screen can navigate or open source records.
use crate::app::State;
use crate::theme::hex;
use rune::{El, Tx};
use rune_kit::Kit;

pub(crate) const ACCENT: &str = "#48E5DC";
pub(crate) const SELECTED: &str = "#103236";
pub(crate) const INK: &str = "#EFF5FF";
pub(crate) const MUTED: &str = "#A3B7CE";

pub(crate) const STROKE: &str = "#29384B";
pub(crate) const PANEL: &str = "#101926";

pub(crate) fn label(text: impl Into<String>, size: f32, weight: f32, color: &str, kit: &Kit) -> El {
    rune::text(text.into())
        .font(rune::TextStyle {
            size,
            weight,
            line_height: (size * 1.31).round(),
            tracking: if size <= 11.0 {
                1.1
            } else if size >= 20.0 {
                -0.45
            } else {
                0.0
            },
            ..if weight < 600.0 {
                kit.ty.body
            } else {
                kit.ty.body_medium
            }
        })
        .color(hex(color))
        .min_w(0.0)
        .wrap_anywhere()
}

pub(crate) fn cap(name: &str, kit: &Kit) -> El {
    label(name, 11.0, 650.0, MUTED, kit)
}

pub(crate) fn button(
    key: &str,
    name: &str,
    kit: &Kit,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    rune::row()
        .key(key.to_owned())
        .label(name.to_owned())
        .role("button")
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .cursor(rune::Cursor::Pointer)
        .hover(kit.c.hover)
        .press(kit.c.pressed)
        .center()
        .min_h(37.0)
        .px(12.0)
        .radius(7.0)
        .border(1.0, hex("#3B5064"))
        .on_press_tx(action)
        .child(label(name, 14.0, 500.0, INK, kit))
}

#[derive(Default, Clone)]
pub(crate) struct Selection {
    pub open: bool,
    pub secondary: bool,
    pub selected: Option<String>,
    tab: usize,
    focus: bool,
    choices: bool,
    details: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum Surface {
    Studio,
    Vigil,
    Bbk,
}

impl Surface {
    fn edit(self, s: &mut State, f: impl FnOnce(&mut Selection)) {
        match self {
            Self::Studio => {
                if let Some(e) = &mut s.analysis.exploration {
                    f(&mut e.studio.guide)
                }
            }
            Self::Vigil => f(&mut s.watch.guide),
            Self::Bbk => f(&mut s.bbk.guide),
        }
    }
    pub(crate) fn advance(
        self,
        key: &str,
        title: &str,
        kit: &Kit,
        action: impl Fn(&mut State, &mut Tx) + 'static,
    ) -> El {
        let accent = match self {
            Self::Studio | Self::Vigil => ACCENT,
            Self::Bbk => "#FFCA77",
        };
        rune::row()
            .key(key.to_string())
            .role("button")
            .label(title.to_string())
            .focusable(true)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .cursor(rune::Cursor::Pointer)
            .on_press_tx(action)
            .fill(hex(accent))
            .radius(7.0)
            .px(13.0)
            .min_h(37.0)
            .center()
            .child(label(title, 14.0, 700.0, "#061D24", kit))
    }
    pub(crate) fn enter(self, kit: &Kit) -> El {
        button("review-open", "Guided analysis", kit, move |s, tx| {
            self.edit(s, |v| {
                *v = Selection {
                    open: true,
                    ..Default::default()
                }
            });
            if matches!(self, Self::Bbk) {
                if let Some(t) = &mut s.bbk.timeline {
                    t.playing = false;
                }
            }
            tx.focus("review-close", tx.focus_visible());
            tx.scroll_into_view("review-close");
        })
    }
}

pub(crate) struct Item {
    pub id: String,
    pub name: String,
    pub value: f64,
    pub display: String,
    pub note: String,
    pub source: String,
}

pub(crate) struct Review<'a> {
    pub surface: Surface,
    pub selection: &'a Selection,
    pub title: &'a str,
    pub lens: &'a str,
    pub stage: usize,
    pub question: &'a str,
    pub instruction: &'a str,
    pub unit: &'a str,
    pub method: &'a str,
    pub caveat: &'a str,
    pub rows: &'a [Item],
}

fn space() -> El {
    rune::el().grow(1.0).min_w(0.0)
}
fn line() -> El {
    rune::el().w_full().h(1.0).fill(hex(STROKE))
}
fn flow(compact: bool) -> El {
    if compact {
        rune::col().w_full().gap(10.0)
    } else {
        rune::row().center_y().w_full().gap(10.0)
    }
}

impl Review<'_> {
    pub(crate) fn index(&self) -> usize {
        self.rows
            .iter()
            .position(|r| Some(&r.id) == self.selection.selected.as_ref())
            .unwrap_or(0)
    }
    pub(crate) fn select(&self, i: usize) -> impl Fn(&mut State, &mut Tx) + use<> {
        let id = self.rows[i].id.clone();
        let surface = self.surface;
        move |s, _| {
            surface.edit(s, |v| {
                v.selected = Some(id.clone());
                v.choices = false;
            })
        }
    }
    pub(crate) fn page(&self, width: f32, kit: &Kit, visual: Option<El>, next: Option<El>) -> El {
        let w = (width - 4.0).clamp(200.0, 1138.0);
        let compact = w < 800.0;
        let padding = if compact { 12.0 } else { 25.0 };
        let surface = self.surface;
        let (name, kind, accent, shade, steps): (_, _, _, _, &[&str]) = match surface {
            Surface::Studio => (
                "DATASET STUDIO",
                "FINDINGS",
                ACCENT,
                SELECTED,
                &["Ingest", "Understand", "Explore", "Verify", "Products"],
            ),
            Surface::Vigil => (
                "VIGIL",
                "OBSERVATIONS",
                ACCENT,
                SELECTED,
                &["Current", "Patterns", "Investigate", "Replay"],
            ),
            Surface::Bbk => (
                "BBK STUDIO",
                "RECORDS",
                "#FFCA77",
                "#342B20",
                &["Sessions", "Replay", "Decisions", "Laboratory"],
            ),
        };
        let v = self.selection;
        let index = self.index();
        let selected = &self.rows[index];
        let mut page = rune::col()
            .key("guided-review")
            .w(w)
            .min_w(0.0)
            .gap(21.0)
            .pb(20.0);
        let actions = rune::row()
            .center_y()
            .flex_wrap()
            .gap(9.0)
            .child(button(
                "review-focus",
                if v.focus { "Show steps" } else { "Focus" },
                kit,
                move |s, _| surface.edit(s, |g| g.focus = !g.focus),
            ))
            .child(button("review-close", "All controls", kit, move |s, tx| {
                surface.edit(s, |g| *g = Selection::default());
                tx.focus("review-open", tx.focus_visible());
                tx.scroll_into_view("review-open");
            }));
        if !v.focus {
            let title = rune::col()
                .min_w(0.0)
                .grow(1.0)
                .gap(5.0)
                .child(cap(&format!("{name}    /    GUIDED ANALYSIS"), kit))
                .child(label(
                    self.title,
                    if compact { 19.0 } else { 24.0 },
                    700.0,
                    INK,
                    kit,
                ));
            let mut rail = rune::row()
                .w_full()
                .center_y()
                .gap(if compact { 3.0 } else { 9.0 });
            for (i, step) in steps.iter().enumerate() {
                if i > 0 {
                    rail = rail.child(space().h(1.0).fill(hex("#344459")))
                }
                let current = i == self.stage;
                let node = if compact {
                    rune::col().center()
                } else {
                    rune::row().center_y()
                };
                rail = rail.child(
                    node.gap(6.0)
                        .child(
                            rune::row()
                                .size(25.0, 25.0)
                                .radius(13.0)
                                .center()
                                .fill(hex(if current {
                                    accent
                                } else if i < self.stage {
                                    shade
                                } else {
                                    PANEL
                                }))
                                .border(1.0, hex(if current { accent } else { STROKE }))
                                .child(label(
                                    if i < self.stage {
                                        "✓".into()
                                    } else {
                                        (i + 1).to_string()
                                    },
                                    13.0,
                                    600.0,
                                    if current { PANEL } else { accent },
                                    kit,
                                )),
                        )
                        .child(label(
                            *step,
                            if compact { 10.0 } else { 14.0 },
                            550.0,
                            if current { accent } else { MUTED },
                            kit,
                        )),
                );
            }
            page = page
                .child(flow(compact).child(title).child(actions))
                .child(rail);
        } else {
            page = page.child(actions)
        }
        let count = self.rows.len();
        let mut controls = rune::row()
            .center_y()
            .flex_wrap()
            .gap(7.0)
            .children((!compact).then(|| cap(kind, kit)))
            .child(
                button(
                    "review-choose",
                    &format!("{}  ⌄", selected.name),
                    kit,
                    move |s, _| surface.edit(s, |g| g.choices = !g.choices),
                )
                .max_w(if compact {
                    (w - 165.0).clamp(95.0, 204.0)
                } else {
                    204.0
                })
                .expanded(v.choices),
            )
            .child(label(
                format!("{} / {count}", index + 1),
                13.0,
                500.0,
                MUTED,
                kit,
            ));
        if count > 1 {
            controls = controls
                .child(
                    button(
                        "review-prev",
                        "‹",
                        kit,
                        self.select((index + count - 1) % count),
                    )
                    .label("Previous item"),
                )
                .child(
                    button("review-next", "›", kit, self.select((index + 1) % count))
                        .label("Next item"),
                );
        }
        let mut tabs = rune::row().gap(4.0);
        for (i, title) in ["Visual", "Table", "Source"].into_iter().enumerate() {
            tabs = tabs.child(
                rune::row()
                    .key(format!("review-tab-{i}"))
                    .role("button")
                    .label(title)
                    .cursor(rune::Cursor::Pointer)
                    .focusable(true)
                    .focus_ring(2.0, 2.0, kit.c.border_focus)
                    .checked(i == v.tab)
                    .radius(6.0)
                    .px(10.0)
                    .h(33.0)
                    .center()
                    .fill(hex(if i == v.tab { shade } else { "#141F2E" }))
                    .child(label(
                        title,
                        13.0,
                        650.0,
                        if i == v.tab { accent } else { MUTED },
                        kit,
                    ))
                    .on_press_tx(move |s: &mut State, _| {
                        surface.edit(s, |g| {
                            g.tab = i;
                            g.choices = false;
                        })
                    }),
            );
        }
        let mut bar = rune::col()
            .gap(10.0)
            .w_full()
            .px(padding)
            .py(16.0)
            .fill(hex("#141F2E"))
            .child(
                flow(compact)
                    .child(controls)
                    .children((!compact).then(space))
                    .child(tabs),
            );
        if v.choices {
            bar = bar.child(
                rune::row().flex_wrap().gap(5.0).children(
                    self.rows
                        .iter()
                        .enumerate()
                        .skip(index / 8 * 8)
                        .take(8)
                        .map(|(i, r)| {
                            button(&format!("review-option-{i}"), &r.name, kit, self.select(i))
                                .max_w(220.0)
                        }),
                ),
            )
        }
        let mut body = rune::col()
            .w_full()
            .px(padding)
            .py(18.0)
            .gap(9.0)
            .child(
                rune::row()
                    .center_y()
                    .flex_wrap()
                    .gap(8.0)
                    .child(
                        rune::row()
                            .px(9.0)
                            .py(6.0)
                            .radius(5.0)
                            .fill(hex(shade))
                            .child(cap(&self.lens.to_uppercase(), kit).color(hex(accent))),
                    )
                    .child(space())
                    .child(label(self.unit, 13.0, 450.0, MUTED, kit)),
            )
            .child(
                label(
                    self.question,
                    if compact { 21.0 } else { 31.0 },
                    700.0,
                    INK,
                    kit,
                )
                .role("heading"),
            )
            .child(label(self.instruction, 14.5, 450.0, MUTED, kit));
        let mut chart = rune::col()
            .w_full()
            .padding(if compact { 6.0 } else { 13.0 })
            .radius(9.0)
            .border(1.0, hex(STROKE))
            .fill(hex("#0A121D"));
        if v.tab == 2 {
            chart = chart
                .child(label(&selected.name, 16.0, 650.0, accent, kit))
                .child(label(&selected.source, 15.0, 450.0, INK, kit))
        } else if let Some(visual) = visual.filter(|_| v.tab == 0) {
            chart = chart.child(visual);
        } else {
            let max = if matches!(surface, Surface::Studio) {
                100.0
            } else {
                self.rows.iter().map(|r| r.value).fold(0.0, f64::max)
            };
            for (i, r) in self.rows.iter().enumerate().skip(index / 8 * 8).take(8) {
                let active = i == index;
                let ink = if active { accent } else { INK };
                let mut row = rune::row()
                    .key(format!("review-item-{i}"))
                    .w_full()
                    .min_h(40.0)
                    .px(if compact { 5.0 } else { 12.0 })
                    .gap(8.0)
                    .center_y()
                    .cursor(rune::Cursor::Pointer)
                    .role("button")
                    .label(format!("{} · {}", r.name, r.display))
                    .checked(active)
                    .focusable(true)
                    .focus_ring(2.0, -1.0, kit.c.border_focus)
                    .hover(kit.c.hover)
                    .on_press_tx(self.select(i))
                    .radius(7.0)
                    .child(
                        label(&r.name, if compact { 13.0 } else { 15.0 }, 550.0, ink, kit)
                            .w((w * 0.29).min(172.0)),
                    );
                if active {
                    row = row.fill(hex(shade))
                }
                if v.tab == 1 {
                    row = row.child(label(&r.note, 13.0, 450.0, MUTED, kit).w(0.0).grow(1.0));
                } else {
                    let ratio = if max > 0.0 {
                        (r.value / max).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    row = row.child(
                        rune::row()
                            .grow(1.0)
                            .min_w(0.0)
                            .h(9.0)
                            .radius(5.0)
                            .fill(hex("#1D2A3A"))
                            .child(
                                rune::el()
                                    .w(0.0)
                                    .grow(ratio)
                                    .h(9.0)
                                    .radius(5.0)
                                    .fill(hex(if active { accent } else { "#7296BB" })),
                            )
                            .child(rune::el().w(0.0).grow(1.0 - ratio)),
                    );
                }
                chart = chart.child(
                    row.child(
                        label(&r.display, 14.0, 550.0, ink, kit)
                            .w(if compact { 68.0 } else { 112.0 })
                            .align(rune::Align::End),
                    ),
                );
            }
        }
        body = body.child(rune::col().pt(8.0).w_full().child(chart));
        let mut facts = flow(compact);
        for (i, (head, detail)) in [
            (selected.display.as_str(), selected.note.as_str()),
            ("HOW WE CHECKED", self.method),
            ("WHAT TO KEEP IN MIND", self.caveat),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 && !compact {
                facts = facts.child(rune::el().w(1.0).fill(hex("#364B5A")))
            }
            let fact = rune::col()
                .gap(5.0)
                .min_w(0.0)
                .child(label(
                    head,
                    if i == 0 { 21.0 } else { 11.0 },
                    650.0,
                    if i == 0 { accent } else { MUTED },
                    kit,
                ))
                .child(label(detail, 14.0, 450.0, INK, kit));
            facts = facts.child(if compact {
                fact
            } else {
                fact.w(0.0).grow([0.28, 0.39, 0.33][i])
            });
        }
        let evidence = rune::col()
            .min_w(0.0)
            .grow(1.0)
            .px(padding)
            .py(16.0)
            .gap(12.0)
            .child(
                rune::row()
                    .flex_wrap()
                    .center_y()
                    .gap(9.0)
                    .child(cap("↳    EVIDENCE", kit).color(hex(accent)))
                    .child(label(&selected.name, 14.0, 600.0, INK, kit))
                    .child(space())
                    .child(
                        button(
                            "review-details",
                            if v.details {
                                "Hide details −"
                            } else {
                                "Method & records +"
                            },
                            kit,
                            move |s, _| surface.edit(s, |g| g.details = !g.details),
                        )
                        .expanded(v.details),
                    ),
            )
            .child(facts)
            .children(
                v.details
                    .then(|| label(&selected.source, 14.0, 450.0, INK, kit)),
            );
        let footer = rune::row()
            .w_full()
            .px(padding)
            .py(15.0)
            .center_y()
            .flex_wrap()
            .gap(10.0)
            .child(label(
                format!(
                    "Step {} of {}   ·   {}",
                    self.stage + 1,
                    steps.len(),
                    steps[self.stage]
                ),
                13.0,
                450.0,
                MUTED,
                kit,
            ))
            .child(space())
            .children(next);
        let card = rune::col()
            .w_full()
            .min_w(0.0)
            .fill(hex(PANEL))
            .border(1.0, hex(STROKE))
            .radius(16.0)
            .clip_rounded(16.0)
            .child(bar)
            .child(line())
            .child(body)
            .child(line())
            .child(
                rune::row()
                    .w_full()
                    .fill(hex(shade))
                    .child(rune::el().w(3.0).fill(hex(accent)))
                    .child(evidence),
            )
            .child(line())
            .child(footer);
        rune::row()
            .w_full()
            .child(space())
            .child(page.child(card))
            .child(space())
    }
}
