//! Compare policies on the same mode, with explicit denominators.

use fleetworks_contracts::bbk::GameMode;
use rune::El;
use rune_kit::Kit;

use super::fact;
use super::index;
use super::panel;
use super::report::Totals;
use super::row;
use super::Lab;
use super::OBJECTIVES;
use crate::accessibility::ViewPreferences;
use crate::theme::StatusTone;
use crate::views::count_label;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

struct Measure {
    name: &'static str,
    values: [f64; 2],
    percentage: bool,
}

fn primary(mode: GameMode, t: &Totals, measured: bool) -> Option<Measure> {
    if t.finished() == 0 {
        return None;
    }
    let (name, counts, denominator, percentage) = match mode {
        GameMode::Classic => (
            "Wins per completed game",
            t.wins.map(u64::from),
            u64::from(t.finished()),
            true,
        ),
        GameMode::Discovery if !measured => (
            "Unique cells per game",
            t.scores,
            u64::from(t.finished()),
            false,
        ),
        GameMode::Discovery => (
            "Traversable cells revealed",
            t.scores,
            t.opportunities,
            true,
        ),
        GameMode::Control if measured => ("Scoring rounds held", t.scores, t.opportunities, true),
        GameMode::Control => return None,
    };
    (denominator > 0).then(|| Measure {
        name,
        percentage,
        values: counts
            .map(|n| n as f64 * if percentage { 100.0 } else { 1.0 } / denominator as f64),
    })
}

fn bars(candidate: &str, values: [f64; 2], unit: &str, kit: &Kit) -> El {
    let scale = if unit == "%" {
        100.0
    } else {
        values[0].max(values[1]).max(0.001)
    };
    let mut chart = rune::col().w_full().gap(6.0);
    for ((label, tone), value) in [(candidate, StatusTone::Cyan), ("Planner", StatusTone::Warn)]
        .into_iter()
        .zip(values)
    {
        let fraction = (value / scale).clamp(0.0, 1.0) as f32;
        let mut bar = rune::row().h(7.0).w_full().radius(4.0).fill(kit.c.layer_02);
        if fraction > 0.0 {
            bar = bar.child(
                rune::row()
                    .grow(fraction)
                    .h(7.0)
                    .radius(4.0)
                    .fill(tone.fg()),
            );
        }
        if fraction < 1.0 {
            bar = bar.child(rune::row().grow(1.0 - fraction));
        }
        let display = if unit == " ms" {
            format!("{value:.3} ms")
        } else {
            format!("{value:.1}{unit}")
        };
        chart = chart
            .child(
                row()
                    .child(line(label, kit).color(tone.fg()))
                    .child(rune::spacer())
                    .child(heading(display, kit)),
            )
            .child(bar.a11y_hidden());
    }
    chart
}

pub(super) fn view(lab: &Lab, fixture: bool, kit: &Kit, preferences: ViewPreferences) -> El {
    let Some(report) = &lab.report else {
        let status = if lab.request.is_some() {
            "Checking mirrored starts and timing data…"
        } else {
            "Import a benchmark-neural report against the planner. Laboratory has the command for a new run."
        };
        return panel(rune::col().child(line(status, kit)), preferences);
    };
    let t = &report.totals[index(lab.mode)];
    let mut body = rune::col().w_full().gap(12.0);
    if fixture {
        body = body.child(
            heading("Synthetic fixture · Example results", kit).color(StatusTone::Warn.fg()),
        );
    }
    if t.pairs == 0 {
        let available = OBJECTIVES
            .iter()
            .filter(|&&mode| report.totals[index(mode)].pairs > 0)
            .map(|mode| mode.label())
            .collect::<Vec<_>>()
            .join(", ");
        return body.child(line(
            format!(
                "No {} games. Choose {available} or import another report.",
                lab.mode.label()
            ),
            kit,
        ));
    }
    let title = format!(
        "{} · {} · {} completed · {} incomplete",
        lab.mode.label(),
        count_label(t.pairs.into(), "mirrored pair"),
        t.finished(),
        t.truncated
    );
    let mut comparison = rune::col().child(heading(title, kit));
    if let Some(metric) = primary(lab.mode, t, report.evaluation.is_some()) {
        let delta = metric.values[0] - metric.values[1];
        let (unit, difference) = if metric.percentage {
            ("%", "percentage points")
        } else {
            (" cells", "cells")
        };
        comparison = comparison
            .child(line(metric.name, kit))
            .child(bars(&report.candidate, metric.values, unit, kit))
            .child(quiet(
                format!("Candidate {delta:+.1} {difference} vs planner · Completed games only"),
                kit,
            ));
    } else {
        let reason = if t.finished() == 0 {
            "No completed games available for comparison."
        } else if report.evaluation.is_none() {
            "This report does not include Control round scores."
        } else {
            "No scored rounds available for comparison."
        };
        comparison = comparison.child(line(reason, kit));
    }
    let outcomes = rune::col()
        .key("bbk-outcome-evidence")
        .w_full()
        .gap(4.0)
        .child(fact(
            "Outcomes",
            format!(
                "{} · {} · {}",
                count_label(t.wins[0].into(), "candidate win"),
                count_label(t.wins[1].into(), "planner win"),
                count_label(t.draws.into(), "draw"),
            ),
            kit,
        ))
        .child(fact(
            "All attempts",
            format!(
                "{} · {}",
                count_label(t.decisions, "decision"),
                count_label(t.turns, "turn")
            ),
            kit,
        ));
    body = body
        .child(panel(comparison, preferences))
        .child(crate::guided::evidence(outcomes, kit));
    let inference = &report.inference;
    let mut cost = rune::col().child(heading("Elapsed decision time · Lower is faster", kit));
    if let Some(e) = &report.evaluation {
        if let Some(timing) = e.modes.iter().find(|timing| timing.mode == lab.mode) {
            let [candidate, planner] = timing.decisions;
            if candidate != 0 && planner != 0 {
                cost = cost.child(line(format!("{} decision time p95 · {candidate} candidate and {planner} planner decisions", lab.mode.label()), kit))
                    .child(bars(&report.candidate, timing.p95_decision_us.map(|us| us as f64 / 1000.0), " ms", kit))
                    .child(quiet("Both clocks include candidate generation. The neural clock includes worker transport.", kit));
            } else {
                cost = cost.child(quiet(
                    "Insufficient decisions for a timing comparison.",
                    kit,
                ));
            }
        }
        cost = cost
            .child(fact("Shared limits", format!("{} actions per unit turn · {} turns per game", e.max_actions_per_unit_turn, e.max_unit_turns), kit))
            .child(quiet("Strict evaluation · No fallback or rejected choices in a successful run. Either failure stops the benchmark.", kit));
    } else {
        cost = cost.child(quiet("Earlier report · Planner latency, budgets, fallback and rejection counts unavailable. Run the current trainer for paired timings and objective percentages.", kit));
    }
    let roster = if report.squads {
        "Squad schedule"
    } else {
        "Mixed rosters"
    };
    let timings = rune::col()
        .key("bbk-timing-evidence")
        .w_full()
        .gap(4.0)
        .child(quiet(
            format!(
                "Worker round trip across all modes · {} decisions · p50 {} µs · p95 {} µs",
                inference.decisions, inference.p50_round_trip_us, inference.p95_round_trip_us
            ),
            kit,
        ))
        .child(quiet(
            format!(
                "V4 · Planner v{} · Seed {} · {roster} · {}",
                report.planner, report.seed, report.provenance
            ),
            kit,
        ))
        .child(quiet(
            "Local report · Identity unverified. Results describe this sample only. Transfer to dataset analysis is untested. Deployment unchanged.",
            kit,
        ));
    body.child(panel(cost, preferences))
        .child(crate::guided::evidence(timings, kit))
}

pub(super) fn guided(state: &crate::app::State, width: f32, kit: &Kit) -> Option<El> {
    use crate::guided::review::{Item, Review, Surface};
    let lab = &state.bbk.lab;
    let report = lab.report.as_ref()?;
    let totals = &report.totals[index(lab.mode)];
    if totals.finished() == 0 || lab.error.is_some() || lab.request.is_some() {
        return None;
    }
    let selection = &state.bbk.guide;
    if !selection.open {
        return Some(Surface::Bbk.enter(kit));
    }
    let timing = report.evaluation.as_ref().and_then(|e| {
        e.modes
            .iter()
            .find(|m| m.mode == lab.mode && m.decisions.iter().all(|n| *n > 0))
    });
    let latency = selection.secondary && timing.is_some();
    let mut items = Vec::new();
    let source = format!(
        "{} · {} mirrored pairs · {} completed · {} incomplete",
        lab.mode.label(),
        totals.pairs,
        totals.finished(),
        totals.truncated
    );
    for (i, name) in [report.candidate.as_str(), "Planner", "Draw"]
        .into_iter()
        .enumerate()
    {
        let (value, display, note) = if let Some(t) = timing.filter(|_| latency) {
            if i == 2 {
                break;
            }
            let ms = t.p95_decision_us[i] as f64 / 1000.0;
            (
                ms,
                format!("{ms} ms"),
                format!("p95 across {} decisions", t.decisions[i]),
            )
        } else {
            let count = if i == 2 { totals.draws } else { totals.wins[i] };
            (
                f64::from(count),
                count.to_string(),
                format!("Of {} completed games", totals.finished()),
            )
        };
        items.push(Item {
            id: i.to_string(),
            name: name.to_owned(),
            value,
            display,
            note,
            source: source.clone(),
        });
    }
    let review = Review {
        surface: Surface::Bbk,
        selection,
        title: "BBK · Laboratory",
        lens: if latency {
            "Decision latency"
        } else {
            "Laboratory"
        },
        stage: 3,
        question: if latency {
            "How long did the policies take to decide?"
        } else {
            "How did the two policies compare?"
        },
        instruction: if latency {
            "Compare p95 decision time under the same test budget."
        } else {
            "Compare wins and draws across completed games."
        },
        unit: lab.mode.label(),
        method: if latency {
            "Read the recorded 95th percentile for each policy."
        } else {
            "Count wins and draws across completed games in mirrored pairs."
        },
        caveat: if latency {
            "The neural clock includes worker transport."
        } else {
            "Incomplete games are excluded. A small sample cannot establish superiority."
        },
        rows: &items,
    };
    let next = timing.map(|_| {
        Surface::Bbk.advance(
            "review-continue",
            if latency {
                "Outcomes   →"
            } else {
                "Decision latency   →"
            },
            kit,
            move |s, _| {
                s.bbk.guide.secondary = !latency;
                s.bbk.guide.selected = None;
            },
        )
    });
    Some(review.page(width - 40.0, kit, None, next))
}
