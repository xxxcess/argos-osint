//! A single finding, its interactive visual, and the evidence for the active mark.
mod bars;
mod coverage;
mod links;
mod verify;

use super::*;
use crate::theme::hex;
use fleetworks_contracts::analysis::Lens;

use crate::guided::review::{button, cap, label, ACCENT, INK, MUTED, PANEL, STROKE};

fn edit(state: &mut State, f: impl FnOnce(&mut StudioView)) {
    if let Some(e) = &mut state.analysis.exploration {
        f(&mut e.studio);
    }
}

fn pick(index: usize) -> impl Fn(&mut State, &mut Tx) + Copy {
    move |state, tx| {
        let Some(e) = state.analysis.exploration.as_ref() else {
            return;
        };
        let Some(s) = e.displayed_snapshot() else {
            return;
        };
        let phase = e.review_phase.unwrap_or_else(|| Phase::current(&s.run));
        let Some(&(finding, selected)) = stage_findings(s, phase).get(e.review_step) else {
            return;
        };
        let mark = if matches!(s.run.lens, Lens::EntityLinkReview | Lens::Nexus) {
            let Some(mark) = links::source_indices(selected).get(index).copied() else {
                return;
            };
            mark
        } else {
            index
        };
        state.select_studio_mark(finding, mark, None, tx);
        edit(state, |v| v.show_filters = false);
    }
}

fn supports(lens: Lens, f: &Finding) -> bool {
    if matches!(
        f.verification,
        fleetworks_contracts::analysis::Verification::Rejected
            | fleetworks_contracts::analysis::Verification::Unsupported
    ) {
        return false;
    }
    match lens {
        Lens::EntityLinkReview | Lens::Nexus => !links::options(f).is_empty(),
        Lens::ChangeInvestigation => f.chart.as_ref().is_some_and(|c| {
            c.kind == ChartKind::Paired
                && !c.marks.is_empty()
                && c.marks
                    .iter()
                    .all(|m| m.comparison.is_some() && m.section.is_none())
        }),
        Lens::Spectrum
        | Lens::Sentinel
        | Lens::Ensemble
        | Lens::Pulse
        | Lens::Oracle
        | Lens::ModelReadiness => f.chart.as_ref().is_some_and(|c| {
            matches!(c.kind, ChartKind::Bars | ChartKind::Line)
                && !c.marks.is_empty()
                && c.marks.iter().all(|m| {
                    m.section.is_none()
                        && m.comparison.is_none()
                        && m.value.as_f64().is_some_and(|n| n >= 0.0)
                })
        }),
        _ => false,
    }
}

pub(super) fn active(e: &Exploration, s: &AnalysisExploration) -> bool {
    let phase = e.review_phase.unwrap_or_else(|| Phase::current(&s.run));
    if e.viewing_guided_history()
        || e.show_guided_history
        || e.studio.intelligence_panel.is_some()
        || (e.studio.combine_fields && !e.studio.guide.open)
        || e.studio.lesson != StudioLesson::Result
    {
        return false;
    }
    if e.studio.guide.open && coverage::available(s, phase) {
        return true;
    }
    let primary = matches!(
        s.run.lens,
        Lens::ModelReadiness | Lens::EntityLinkReview | Lens::ChangeInvestigation
    );
    !e.studio.full_controls
        && (e.studio.guide.open || primary && matches!(phase, Phase::Explore | Phase::Verify))
        && stage_findings(s, phase)
            .get(e.review_step)
            .is_some_and(|(_, f)| supports(s.run.lens, f))
}

fn navigate(state: &mut State, phase: Phase, tx: &mut Tx) {
    // Phase ordering may change. Carry only the same saved finding and mark.
    let carry = state.analysis.exploration.as_ref().and_then(|e| {
        let s = e.displayed_snapshot()?;
        let current = e.review_phase.unwrap_or_else(|| Phase::current(&s.run));
        let index = stage_findings(s, current).get(e.review_step)?.0;
        let step = stage_findings(s, phase)
            .iter()
            .position(|(i, _)| *i == index)?;
        Some((step, index, e.studio.selected_mark))
    });
    state.select_analysis_stage(phase, tx);
    if let Some((step, index, mark)) = carry {
        state.select_studio_finding(phase, step, tx);
        if let Some(mark) = mark {
            state.select_studio_mark(index, mark, None, tx);
        }
    }
    edit(state, |v| {
        v.guide = Default::default();
        v.guide.open = true;
        v.full_controls = false;
        v.show_menu = false;
    });
}

impl State {
    pub(crate) fn guided_canvas(&self) -> bool {
        use crate::workspace_navigation::WorkspaceRoute;
        self.workspace_route() == WorkspaceRoute::Studio
            && self
                .analysis
                .exploration
                .as_ref()
                .is_some_and(|e| e.open && e.displayed_snapshot().is_some_and(|s| active(e, s)))
    }
}

pub(super) fn entry_control(s: &AnalysisExploration, selected: Phase, kit: &Kit) -> Option<El> {
    if coverage::available(s, selected) {
        return Some(crate::guided::review::Surface::Studio.enter(kit));
    }
    let phase = if !matches!(
        s.run.lens,
        Lens::ChangeInvestigation | Lens::ModelReadiness | Lens::EntityLinkReview
    ) {
        selected
    } else if s.run.lens == Lens::ChangeInvestigation {
        Phase::Explore
    } else {
        Phase::Verify
    };
    if phase > Phase::current(&s.run) {
        return None;
    }
    let step = stage_findings(s, phase)
        .iter()
        .position(|(_, f)| supports(s.run.lens, f))?;
    Some(button(
        "guided-open",
        "Guided analysis",
        kit,
        move |state, tx| {
            navigate(state, phase, tx);
            state.select_studio_finding(phase, step, tx);
            edit(state, |v| {
                v.full_controls = false;
                v.guide.open = true;
                v.filter = None;
                v.combine_fields = false;
                v.table = false;
                v.show_filters = false;
                v.show_findings = false;
                v.lesson = StudioLesson::Result;
            });
        },
    ))
}

fn stages(phase: Phase, live: Phase, compact: bool, kit: &Kit) -> El {
    let mut rail = rune::row()
        .key("analysis-studio-stages")
        .center_y()
        .w_full()
        .gap(if compact { 3.0 } else { 10.0 });
    for (i, p) in Phase::ALL.into_iter().enumerate() {
        if i > 0 {
            rail = rail.child(rune::el().h(1.0).grow(1.0).fill(hex("#344459")))
        }
        let current = p == phase;
        let color = if current { ACCENT } else { MUTED };
        let diameter = if compact { 21.0 } else { 26.0 };
        let item = if compact {
            rune::col().center()
        } else {
            rune::row().center_y()
        };
        let mut item = item
            .key(p.key())
            .gap(if compact { 4.0 } else { 8.0 })
            .role("button")
            .label(p.label())
            .checked(current)
            .child(
                rune::row()
                    .size(diameter, diameter)
                    .radius(14.0)
                    .center()
                    .fill(hex(if current {
                        ACCENT
                    } else if p < phase {
                        "#103438"
                    } else {
                        PANEL
                    }))
                    .border(
                        1.0,
                        hex(if p > phase {
                            "#425066"
                        } else if current {
                            ACCENT
                        } else {
                            "#103438"
                        }),
                    )
                    .child(label(
                        if p < phase {
                            "✓".into()
                        } else {
                            (i + 1).to_string()
                        },
                        13.0,
                        600.0,
                        if current {
                            PANEL
                        } else if p < phase {
                            ACCENT
                        } else {
                            MUTED
                        },
                        kit,
                    )),
            )
            .child(label(
                p.label(),
                if compact { 10.0 } else { 14.0 },
                if current { 650.0 } else { 500.0 },
                color,
                kit,
            ));
        if p <= live {
            item = item
                .focusable(true)
                .focus_ring(2.0, 2.0, kit.c.border_focus)
                .cursor(rune::Cursor::Pointer)
                .on_press_tx(move |state: &mut State, tx| navigate(state, p, tx));
        }
        rail = rail.child(item.disabled(p > live));
    }
    rail
}

fn tab(
    key: &str,
    name: &str,
    active: bool,
    kit: &Kit,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    rune::row()
        .key(key.to_owned())
        .role("button")
        .label(name.to_owned())
        .checked(active)
        .focusable(true)
        .cursor(rune::Cursor::Pointer)
        .focus_ring(2.0, 1.0, kit.c.border_focus)
        .hover(kit.c.hover)
        .on_press_tx(action)
        .px(11.0)
        .h(33.0)
        .center()
        .radius(7.0)
        .fill(hex(if active { "#103438" } else { "#141F2E" }))
        .child(label(
            name,
            13.0,
            650.0,
            if active { ACCENT } else { MUTED },
            kit,
        ))
}

fn gap() -> El {
    rune::el().grow(1.0).min_w(0.0)
}
fn rule() -> El {
    rune::el().h(1.0).w_full().fill(hex(STROKE))
}

fn toolbar(
    e: &Exploration,
    s: &AnalysisExploration,
    phase: Phase,
    choices: &[(String, String)],
    pos: usize,
    compact: bool,
    kit: &Kit,
) -> El {
    let view = &e.studio;
    let n = choices.len();
    let mut actions = rune::row()
        .center_y()
        .gap(if compact { 4.0 } else { 10.0 })
        .flex_wrap();

    let findings = stage_findings(s, phase);
    let f = findings[e.review_step].1;
    let group = f
        .chart
        .as_ref()
        .and_then(|c| c.x_label.as_ref())
        .map(|g| format!("By {g}"));
    if !compact && (group.is_some() || findings.len() == 1) {
        actions = actions.child(cap("FINDINGS", kit));
    }
    if findings.len() > 1 {
        actions = actions.child(
            button(
                FINDINGS_KEY,
                &format!("{}  ⌄", group.as_deref().unwrap_or("FINDINGS")),
                kit,
                |state, _| {
                    edit(state, |v| {
                        v.show_findings = !v.show_findings;
                        v.show_filters = false
                    })
                },
            )
            .expanded(view.show_findings)
            .max_w(175.0),
        );
    }
    actions = actions.child(
        button(
            "analysis-studio-filter",
            &format!("{}  ⌄", choices[pos].0),
            kit,
            |state, _| {
                edit(state, |v| {
                    v.show_filters = !v.show_filters;
                    v.show_findings = false
                })
            },
        )
        .expanded(view.show_filters)
        .max_w(230.0),
    );
    if !compact {
        actions = actions.child(label(format!("{} / {n}", pos + 1), 14.0, 500.0, MUTED, kit));
    }
    actions = actions
        .child(button("guided-prev", "‹", kit, pick((pos + n - 1) % n)).label("Previous value"))
        .child(button("guided-next", "›", kit, pick((pos + 1) % n)).label("Next value"));
    let tabs = rune::row()
        .gap(3.0)
        .child(tab(
            "analysis-studio-visual",
            "Visual",
            !view.table && view.evidence_opener.is_none(),
            kit,
            |state, _| {
                edit(state, |v| {
                    v.table = false;
                    v.evidence_opener = None
                })
            },
        ))
        .child(tab(
            "analysis-studio-table",
            "Table",
            view.table && view.evidence_opener.is_none(),
            kit,
            |state, _| {
                edit(state, |v| {
                    v.table = true;
                    v.evidence_opener = None
                })
            },
        ))
        .child(tab(
            "guided-source",
            "Source",
            view.evidence_opener.is_some(),
            kit,
            |state, tx| edit(state, |v| v.inspect_evidence("guided-source", tx)),
        ));
    let strip = if compact {
        rune::col().gap(10.0).child(actions)
    } else {
        rune::row()
            .flex_wrap()
            .center_y()
            .child(actions)
            .child(gap())
    };

    let mut bar = rune::col()
        .w_full()
        .gap(10.0)
        .px(if compact { 14.0 } else { 25.0 })
        .py(16.0)
        .fill(hex("#141F2E"))
        .child(strip.w_full().child(tabs));
    if view.show_filters {
        bar = bar.child(
            rune::row()
                .gap(6.0)
                .flex_wrap()
                .children(choices.iter().enumerate().map(|(i, (name, _))| {
                    button(
                        &format!("analysis-studio-filter-{i}"),
                        name,
                        kit,
                        move |state, tx| {
                            pick(i)(state, tx);
                            focus_control(tx, "analysis-studio-filter");
                        },
                    )
                    .max_w(224.0)
                })),
        );
    }
    if view.show_findings {
        bar = bar.child(
            rune::col()
                .gap(5.0)
                .children(findings.iter().enumerate().map(|(i, (_, f))| {
                    button(&finding_key(i), &f.title, kit, select_step(phase, i, false)).w_full()
                })),
        );
    }
    bar
}

fn fact(value: &str, note: &str, primary: bool, kit: &Kit) -> El {
    rune::col()
        .min_w(0.0)
        .gap(7.0)
        .child(if primary {
            label(value, 23.0, 700.0, ACCENT, kit)
        } else {
            cap(value, kit)
        })
        .child(label(note, 13.5, 450.0, "#D9E5F2", kit))
}

fn evidence(f: &Finding, choice: &(String, String), pos: usize, compact: bool, kit: &Kit) -> El {
    let mut value = choice.1.clone();
    let mut note = "Candidate pair".to_owned();
    if let Some((chart, mark)) = f
        .chart
        .as_ref()
        .and_then(|c| c.marks.get(pos).map(|m| (c, m)))
    {
        note = if let Some(total) = mark.denominator {
            format!("{} of {total} · {}", mark.value, chart.unit)
        } else {
            chart.unit.clone()
        };
        if let Some(first) = &mark.comparison {
            let diff = mark.value.as_f64().unwrap_or_default() - first.as_f64().unwrap_or_default();
            let unit = if chart.unit == "minutes" {
                "min"
            } else {
                chart.unit.as_str()
            };
            value = if diff.is_finite() {
                format!("{diff:+.2}")
            } else {
                "Out of range".into()
            };
            value = format!(
                "{} {unit}",
                value.trim_end_matches('0').trim_end_matches('.')
            );
            let [a, b] = chart
                .comparison_labels
                .clone()
                .unwrap_or(["Earlier".into(), "Later".into()]);
            note = format!("{a} · {first} {unit}   /   {b} · {} {unit}", mark.value);
        }
    }
    let caution = f.limitations.first().unwrap_or(&f.detail);
    let items = [
        fact(&value, &note, true, kit),
        fact("HOW WE CHECKED", &f.method, false, kit),
        fact("WHAT TO KEEP IN MIND", caution, false, kit),
    ];
    let mut grid = if compact {
        rune::col().gap(14.0)
    } else {
        rune::row().gap(21.0)
    };
    for (i, item) in items.into_iter().enumerate() {
        if !compact && i > 0 {
            grid = grid.child(rune::el().w(1.0).fill(hex("#364B5A")));
        }
        grid = grid.child(if compact {
            item
        } else {
            item.w(0.0).grow([0.28, 0.39, 0.33][i])
        });
    }
    rune::row()
        .w_full()
        .fill(hex("#102730"))
        .child(rune::el().w(3.0).fill(hex(ACCENT)))
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .px(if compact { 12.0 } else { 23.0 })
                .py(15.0)
                .gap(12.0)
                .child(
                    rune::row()
                        .center_y()
                        .flex_wrap()
                        .gap(10.0)
                        .child(cap("↳   EVIDENCE", kit).color(hex(ACCENT)))
                        .child(label(&choice.0, 14.0, 650.0, INK, kit))
                        .child(gap())
                        .child(button(
                            EVIDENCE_KEY,
                            "Method & records +",
                            kit,
                            |state, tx| edit(state, |v| v.inspect_evidence(EVIDENCE_KEY, tx)),
                        )),
                )
                .child(grid.w_full()),
        )
}

fn footer(phase: Phase, live: Phase, lens: Lens, compact: bool, kit: &Kit) -> El {
    let (back, next, go, step) = if phase == Phase::Explore {
        (
            Phase::Initialize,
            Phase::Verify,
            if lens == Lens::ChangeInvestigation {
                "Verify change"
            } else {
                "Verify"
            },
            3,
        )
    } else if phase == Phase::Publish {
        (Phase::Verify, Phase::Publish, "Open product", 5)
    } else {
        (Phase::Explore, Phase::Publish, "See products", 4)
    };
    let mut row = rune::row()
        .w_full()
        .center_y()
        .px(if compact { 14.0 } else { 25.0 })
        .py(15.0)
        .child(button(
            "guided-back",
            &format!("‹   {}", back.label()),
            kit,
            move |state, tx| navigate(state, back, tx),
        ))
        .child(gap());
    if !compact {
        row = row
            .child(label(
                format!("Step {step} of 5   ·   {}", phase.label()),
                13.0,
                450.0,
                MUTED,
                kit,
            ))
            .child(gap());
    }
    if next <= live {
        row = row.child(
            rune::row()
                .key("guided-next-stage")
                .role("button")
                .label(go)
                .focusable(true)
                .cursor(rune::Cursor::Pointer)
                .focus_ring(2.0, 2.0, kit.c.border_focus)
                .on_press_tx(move |state: &mut State, tx| {
                    if phase == Phase::Publish {
                        state.open_analysis_exploration_product(tx)
                    } else {
                        navigate(state, next, tx)
                    }
                })
                .fill(hex(ACCENT))
                .radius(7.0)
                .px(13.0)
                .h(37.0)
                .center()
                .child(label(format!("{go}   →"), 14.0, 700.0, "#061D24", kit)),
        );
    } else {
        row = row.child(label("Waiting for results", 13.0, 500.0, MUTED, kit));
    }
    row
}

pub(super) fn render(
    state: &State,
    e: &Exploration,
    s: &AnalysisExploration,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let live = Phase::current(&s.run);
    let phase = e.review_phase.unwrap_or(live);
    if coverage::available(s, phase) {
        let mut page = rune::col().w_full();
        if state.analysis_can_cancel(s.run.status) {
            page = page.child(cancel_action(e, preferences, kit));
        }
        return page.child(coverage::page(e, s, phase, width, kit));
    }
    let (index, f) = stage_findings(s, phase)[e.review_step];
    let lens = s.run.lens;
    let view = &e.studio;
    let w = (width - 4.0).clamp(270.0, 1048.0);
    let compact = w < 850.0;
    let pad = if compact { 14.0 } else { 20.0 };
    let plot = w - 2.0 * pad - 2.0;
    let choices = if matches!(lens, Lens::EntityLinkReview | Lens::Nexus) {
        links::options(f)
    } else {
        f.chart
            .iter()
            .flat_map(|c| &c.marks)
            .map(|m| (m.label.clone(), m.value.to_string()))
            .collect()
    };
    let pos = if matches!(lens, Lens::EntityLinkReview | Lens::Nexus) {
        let indices = links::source_indices(f);
        view.selected_mark
            .and_then(|i| {
                indices
                    .iter()
                    .position(|&row| row == i)
                    .or_else(|| links::matching_path(f, i))
            })
            .unwrap_or(0)
    } else {
        view.selected_mark.unwrap_or(0)
    }
    .min(choices.len() - 1);
    let heading = rune::col()
        .gap(5.0)
        .min_w(0.0)
        .grow(1.0)
        .child(label(
            &e.source_title,
            if compact { 19.0 } else { 24.0 },
            700.0,
            INK,
            kit,
        ))
        .child(
            quiet(
                format!(
                    "{} · {} · Guided analysis",
                    count_label(s.context.rows_profiled, "record"),
                    count_label(s.context.observed_fields.len() as u64, "field"),
                ),
                kit,
            )
            .wrap(),
        );
    let controls = rune::row()
        .center_y()
        .flex_wrap()
        .gap(10.0)
        .child(button(
            "analysis-studio-focus",
            if view.focus { "Show steps" } else { "Focus" },
            kit,
            |state, _| edit(state, |v| v.focus = !v.focus),
        ))
        .child(
            button(
                "guided-menu",
                &format!("{}   ⌄", lens.label()),
                kit,
                |state, _| edit(state, |v| v.show_menu = !v.show_menu),
            )
            .expanded(view.show_menu),
        );
    let mut header = if compact {
        rune::col().gap(10.0)
    } else {
        rune::row().center_y()
    };
    header = header.w_full().child(heading).child(controls);
    let mut page = rune::col()
        .key("guided-analysis")
        .w(w)
        .min_w(0.0)
        .gap(14.0)
        .pt(if compact { 6.0 } else { 4.0 })
        .pb(14.0);
    if !view.focus {
        page = page.child(header);
    } else {
        page = page.child(controls_for_focus(kit));
    }
    if view.show_menu && !view.focus {
        page = page.child(
            rune::row()
                .flex_wrap()
                .gap(8.0)
                .child(button(
                    "guided-advanced",
                    "All controls",
                    kit,
                    |state, tx| {
                        edit(state, |v| {
                            v.full_controls = true;
                            v.guide = Default::default();
                            v.show_menu = false;
                            v.show_filters = false;
                            v.focus = false;
                        });
                        focus_control(tx, "guided-open");
                    },
                ))
                .child(back_action(preferences, kit))
                .child(save_action(state, e, preferences, kit))
                .child(view_job_action(preferences, kit)),
        );
    }
    if !view.focus {
        page = page.child(stages(phase, live, compact, kit));
    }
    if e.bookmark.is_some() {
        page = page.child(resume_action(state, preferences, kit));
    }
    if state.analysis_can_cancel(s.run.status) {
        page = page.child(cancel_action(e, preferences, kit));
    }
    let mut card = rune::col()
        .w_full()
        .min_w(0.0)
        .fill(hex(PANEL))
        .border(1.0, hex(STROKE))
        .radius(16.0)
        .clip_rounded(16.0)
        .child(toolbar(e, s, phase, &choices, pos, compact, kit))
        .child(rule());
    let readiness = lens == Lens::ModelReadiness;
    let cutoff = readiness
        && f.chart
            .as_ref()
            .is_some_and(|c| c.unit == "Values recorded after cutoff");
    let comparison = (phase == Phase::Verify && lens == Lens::ChangeInvestigation)
        .then(|| verify::columns(f, pos, kit))
        .flatten();
    let badge = if comparison.is_some() {
        "VERIFY CHANGE".into()
    } else if phase == Phase::Publish {
        "PUBLISHED".into()
    } else if cutoff && !f.limitations.is_empty() {
        "NEEDS INPUT".to_string()
    } else {
        lens.label().to_uppercase()
    };
    let meta = match &f.chart {
        Some(c) if c.kind == ChartKind::Paired => {
            let [a, b] = c
                .comparison_labels
                .clone()
                .unwrap_or(["Earlier".into(), "Later".into()]);
            format!("Mean {}  •  ○ {a}  ● {b}", c.unit)
        }
        Some(c) if cutoff => format!(
            "{} • {} accounts",
            c.unit,
            super::profile::number(f.denominator.unwrap_or(s.context.rows_profiled))
        ),
        Some(c) => format!(
            "{}  •  {}",
            c.unit,
            count_label(f.denominator.unwrap_or(s.context.rows_profiled), "record")
        ),
        None => "Candidate pair • one hop".into(),
    };
    let mut tags = rune::row().center_y().gap(8.0).flex_wrap().child(
        rune::row()
            .px(9.0)
            .py(6.0)
            .radius(5.0)
            .fill(hex(if readiness { "#392C1B" } else { "#103438" }))
            .child(cap(&badge, kit).color(hex(if readiness { "#FFCB76" } else { ACCENT }))),
    );
    if !compact {
        tags = tags.child(gap());
    }
    tags = tags.child(label(meta, 13.0, 450.0, MUTED, kit));
    let title = if view.combine_fields && !view.table {
        "Which fields share the same distribution?".to_owned()
    } else if comparison.is_some() {
        format!("Can the change for {} be reproduced?", choices[pos].0)
    } else {
        f.title.clone()
    };
    let prompt = match lens {
        _ if comparison.is_some() => "Inspect the counts and totals behind the reported means.",
        Lens::ChangeInvestigation
            if f.chart.as_ref().and_then(|c| c.x_label.as_deref()) == Some("region")
                && f.method.starts_with("Weekly mean") =>
        {
            "Compare each region across the two weeks. Select a row to see the calculation."
        }
        Lens::ChangeInvestigation => {
            "Compare the two periods. Select a row to see the calculation."
        }
        Lens::EntityLinkReview => "Trace each shared value back to the two source records.",
        _ if cutoff => "Inspect which features became available after the prediction cutoff.",
        _ => "Select a row to inspect the evidence behind this check.",
    };
    let mut body = rune::col()
        .w_full()
        .min_w(0.0)
        .px(pad)
        .pt(if compact { 12.0 } else { 15.0 })
        .pb(12.0)
        .gap(7.0)
        .child(tags)
        .child(
            label(title, if compact { 21.0 } else { 29.0 }, 700.0, INK, kit)
                .role("heading")
                .key(if view.combine_fields && !view.table {
                    "guided-combined-heading"
                } else {
                    "analysis-exploration-heading"
                }),
        )
        .child(label(prompt, 14.5, 450.0, MUTED, kit));
    let combined = if lens == Lens::Spectrum && !view.table {
        combined::view(
            &stage_findings(s, phase),
            e.review_step,
            phase,
            view,
            plot,
            preferences,
            kit,
        )
    } else {
        None
    };
    let visual = if view.table {
        finding_table(f, f.chart.as_ref(), index, view, plot, true, kit)
    } else if let Some(plot) = comparison {
        plot
    } else if matches!(lens, Lens::EntityLinkReview | Lens::Nexus) {
        links::graph(f, pos, plot, kit)
    } else if let Some(chart) = &f.chart {
        if chart.kind == ChartKind::Line {
            finding_visual(
                s,
                phase,
                &stage_findings(s, phase),
                e.review_step,
                index,
                f,
                plot,
                false,
                view,
                preferences,
                kit,
            )
        } else {
            bars::graph(chart, pos, plot, kit)
        }
    } else {
        rune::col()
    };
    let showing_combined = view.combine_fields && combined.is_some();
    if let Some(combined) = combined {
        body = body.child(combined);
    }
    if !showing_combined {
        body = body.child(rune::col().w_full().pt(9.0).child(visual));
    }
    card = card
        .child(body)
        .child(rule())
        .child(evidence(f, &choices[pos], pos, compact, kit))
        .child(rule());
    if view.evidence_opener.is_some() {
        let (details, saved) = evidence_content(s, index, f, view, preferences, kit);
        card = card
            .child(
                rune::col()
                    .key("evidence-inspector")
                    .padding(pad)
                    .gap(10.0)
                    .child(button(
                        evidence_inspector::RETURN_KEY,
                        "Back to analysis",
                        kit,
                        State::close_studio_inspector,
                    ))
                    .children(saved)
                    .child(
                        quiet(
                            format!(
                                "{} · Revision {} · Run {}",
                                e.source_title, s.run.scope.revision, s.run.job_id
                            ),
                            kit,
                        )
                        .key("analysis-studio-evidence-source")
                        .wrap_anywhere(),
                    )
                    .child(line(&f.detail, kit).wrap_anywhere())
                    .child(details),
            )
            .child(rule());
    }
    page = page.child(card.child(footer(phase, live, lens, compact, kit)));
    rune::row().w_full().child(gap()).child(page).child(gap())
}

fn controls_for_focus(kit: &Kit) -> El {
    button("analysis-studio-focus", "Show steps", kit, |state, _| {
        edit(state, |v| v.focus = false)
    })
}
