//! Guided lessons and continuation over a single pinned exploration.
use fleetworks_contracts::analysis::{
    AnalysisExploration, ChartKind, Finding, FindingData, Lens, Stage, StageStatus,
};
use rune::{El, LineCap, Shape, Tx};
use rune_kit::Kit;
use std::collections::BTreeSet;

use super::{
    focus_control, stage_findings, title_label, ActionButton, Exploration, MetalFinish, Phase,
    State, StudioLesson, ViewPreferences, GUIDED_NEXT,
};
use crate::icons;
use crate::presentation::{dots, lesson_heading};
use crate::theme::{self, hex};
use crate::views::{count_label, line, quiet};

const QUESTIONS: &str = "analysis-studio-questions";
const RESULT: &str = "analysis-studio-result";
pub(super) const NEXT_LENS: &str = "analysis-studio-next-lens";
const LENS_BACK: &str = "analysis-studio-lens-back";
const START: &str = "analysis-exploration-start";

// The branch is decorative. The source and all destinations remain readable
// in order when the narrow layout stacks them or assistive technology is used.
fn branches(source: El, items: Vec<El>, width: f32, kit: &Kit) -> El {
    let compact = width < 520.0;
    let count = items.len();
    let mut choices = rune::col().min_w(0.0).gap(16.0);
    for item in items {
        choices = choices.child(item.w_full().min_w(0.0).min_h(48.0));
    }
    if compact {
        return rune::col()
            .w_full()
            .gap(8.0)
            .child(source)
            .child(choices.w_full());
    }
    let length = (width * 0.16).min(128.0);
    let height = count.saturating_sub(1) as f32 * 64.0 + 4.0;
    let mid = height / 2.0;
    let mut shape = Shape::new();
    for index in 0..count {
        let end = 2.0 + index as f32 * 64.0;
        let mut from = [1.0, mid];
        for step in 1..=24 {
            let t = step as f32 / 24.0;
            let to = [
                1.0 + (length - 2.0) * t,
                mid + (end - mid) * t * t * (3.0 - 2.0 * t),
            ];
            shape = shape.line(from, to, 1.5, LineCap::Round, kit.c.text_muted);
            from = to;
        }
    }
    rune::row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .py(20.0)
        .child(source.w(width * 0.29))
        .child(rune::canvas(shape).size(length, height).a11y_hidden())
        .child(choices.grow(1.0))
}

fn node(value: String, accent: &str, icon: &'static rune::Icon, kit: &Kit) -> El {
    let ink = hex(accent);
    rune::row()
        .center_y()
        .min_w(0.0)
        .gap(10.0)
        .padding(12.0)
        .radius(22.0)
        .border(1.0, ink)
        .child(rune::icon(icon, 20.0).color(ink).a11y_hidden())
        .child(title_label(value, kit).min_w(0.0).shrink())
}

pub(super) fn verification(
    snapshot: &AnalysisExploration,
    finding: &Finding,
    width: f32,
    kit: &Kit,
) -> El {
    // A verification scan and the calculation's denominator are independent.
    // In particular an unread row is not necessarily excluded from a result.
    let receipt = snapshot
        .run
        .receipts
        .iter()
        .find(|r| r.stage == Stage::Verify);
    let read = receipt.filter(|r| matches!(r.status, StageStatus::Running | StageStatus::Complete));
    let total = read.and_then(|r| r.rows_total.filter(|&n| n >= r.rows_read));
    let source = total.map_or_else(|| "Verification".into(), |n| count_label(n, "row"));
    let progress = read.map_or_else(
        || receipt.map_or("Pending", |r| r.status.label()).to_owned(),
        |r| format!("{} read", count_label(r.rows_read, "row")),
    );
    let (other, hint) = match (read, total) {
        (Some(r), Some(n)) => (
            format!("{} unread", count_label(n - r.rows_read, "row")),
            "Rows read for verification may differ from rows used in the calculation.",
        ),
        _ => (
            finding.verification.label().to_owned(),
            "The verification receipt does not report a usable total.",
        ),
    };
    rune::col()
        .w_full()
        .gap(12.0)
        .min_w(0.0)
        .key("analysis-studio-verification-path")
        .child(lesson_heading("How many rows were checked?", kit))
        .child(branches(
            node(source, theme::TEXT_MUTED, &icons::DATA, kit),
            vec![
                node(progress, theme::ACCENT, &icons::OBSERVE, kit),
                node(other, theme::MOLTEN_ACCENT, &icons::SOURCES, kit),
            ],
            width,
            kit,
        ))
        .child(line(hint, kit).wrap())
        .child(quiet(&finding.title, kit).wrap_anywhere())
}

fn switch(page: StudioLesson, focus: impl Into<String>) -> impl Fn(&mut State, &mut Tx) {
    let focus = focus.into();
    move |state, tx| {
        if let Some(exploration) = &mut state.analysis.exploration {
            exploration.studio.reviewing_frontier = false;
            exploration.studio.return_to_roadmap = false;
            exploration.studio.lesson = page;
            focus_control(tx, &focus);
        }
    }
}

pub(super) fn open_lenses(
    key: &'static str,
    focus: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    ActionButton::new("Next lens")
        .key(key)
        .icon(&icons::CHEVRON_RIGHT)
        .on_press_tx(switch(StudioLesson::NextLens, focus.to_owned()))
        .build(kit, preferences, None)
}

pub(super) fn result_footer(
    evidence: El,
    width: f32,
    has_next_lens: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let progress = dots(0, 2 + usize::from(has_next_lens), kit);
    let next = ActionButton::new("Next")
        .key(QUESTIONS)
        .icon(&icons::CHEVRON_RIGHT)
        .on_press_tx(switch(StudioLesson::Questions, RESULT))
        .build(kit, preferences, None);
    let nav = rune::row().center_y().w_full().py(6.0);
    if width >= 690.0 {
        return nav
            .child(rune::row().w(0.0).grow(1.0).child(evidence))
            .child(progress)
            .child(rune::row().w(0.0).grow(1.0).justify_end().child(next));
    }
    rune::col()
        .w_full()
        .gap(if width < 540.0 { 6.0 } else { 10.0 })
        .child(evidence)
        .child(
            nav.child(rune::row().w(76.0))
                .child(rune::spacer())
                .child(progress)
                .child(rune::spacer())
                .child(next),
        )
}

pub(super) fn lens_key(lens: Lens) -> String {
    format!("analysis-studio-lens-{}", lens.id())
}

pub(super) fn follow_up_lenses(snapshot: &AnalysisExploration) -> impl Iterator<Item = Lens> + '_ {
    let mut seen = BTreeSet::new();
    snapshot
        .context
        .eligible_lenses
        .iter()
        .copied()
        .filter(move |&lens| lens != snapshot.run.lens && seen.insert(lens))
}

pub(super) fn lens_focus(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    can_start: bool,
) -> String {
    if !can_start {
        return "analysis-guided-next-lens-title".to_owned();
    }
    if state.analysis_exploration_lens_choice_supported()
        && !exploration.reading()
        && !exploration.changing()
        && !exploration.retrying_start()
    {
        if let Some(lens) = follow_up_lenses(snapshot).next() {
            return lens_key(lens);
        }
    }
    if exploration.reading() || exploration.changing() {
        LENS_BACK.to_owned()
    } else {
        START.to_owned()
    }
}

fn lens_choice(lens: Lens, previous_job_id: &str, disabled: bool, kit: &Kit) -> El {
    let icon = super::super::identity(lens).0;
    let subtitle = super::super::guide::lens_scope(lens);
    let mut choice = rune::row()
        .key(lens_key(lens))
        .role("button")
        .label(format!("Explore {}", lens.label()))
        .description(subtitle)
        .w_full()
        .min_w(0.0)
        .min_h(48.0)
        .gap(8.0)
        .padding(8.0)
        .radius(8.0)
        .fill(kit.c.text_muted.alpha(0.08))
        .hover(kit.c.hover)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .center_y()
        .child(rune::icon(icon, 18.0).color(kit.c.icon_muted).a11y_hidden())
        .child(
            rune::col()
                .min_w(0.0)
                .grow(1.0)
                .gap(3.0)
                .child(line(lens.label(), kit).wrap().a11y_hidden())
                .child(quiet(subtitle, kit).wrap().a11y_hidden()),
        )
        .child(rune::icon(&icons::CHEVRON_RIGHT, 14.0).a11y_hidden());
    if !disabled {
        let previous_job_id = previous_job_id.to_owned();
        let press = move |state: &mut State, tx: &mut Tx| {
            state.start_analysis_exploration_lens(&previous_job_id, lens, tx);
        };
        let keyboard = press.clone();
        choice = choice
            .on_press_tx(press)
            .on_key(move |state: &mut State, event, tx| {
                if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    keyboard(state, tx);
                }
                true
            });
    }
    choice
}

pub(super) fn next_lens(
    state: &State,
    snapshot: &AnalysisExploration,
    exploration: &Exploration,
    has_questions: bool,
    can_start: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let selectable = state.analysis_exploration_lens_choice_supported();
    let disabled = !can_start
        || !selectable
        || exploration.reading()
        || exploration.changing()
        || exploration.retrying_start();
    let choices = rune::col()
        .role("group")
        .label("Eligible lenses")
        .gap(6.0)
        .children(follow_up_lenses(snapshot).map(|lens| {
            if selectable {
                lens_choice(lens, &snapshot.run.job_id, disabled, kit)
            } else {
                quiet(
                    format!(
                        "{} · {}",
                        lens.label(),
                        super::super::guide::lens_scope(lens)
                    ),
                    kit,
                )
                .wrap()
            }
        }));
    let start_label = if !can_start {
        None
    } else if exploration.starting() {
        Some("Starting exploration…")
    } else if exploration.retrying_start() {
        Some("Retry exploration")
    } else if !selectable {
        Some("Continue exploration")
    } else {
        None
    };
    let prompt = if can_start && selectable {
        format!(
            "Choose a lens for revision {}.",
            snapshot.run.scope.revision
        )
    } else if can_start {
        "This workstation selects the next lens automatically.".to_owned()
    } else if crate::analysis::active(&snapshot.run) {
        "Eligible lenses are shown below. Start another lens after the current run publishes."
            .to_owned()
    } else {
        "Eligible lenses are shown below. A follow-up run is unavailable.".to_owned()
    };
    rune::col()
        .key("analysis-studio-lens-lesson")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(
            lesson_heading("Next lens", kit)
                .key("analysis-guided-next-lens-title")
                .focusable(true)
                .focus_ring(2.0, 2.0, kit.c.border_focus),
        )
        .child(quiet(prompt, kit).wrap_anywhere())
        .child(choices)
        .child(
            rune::row()
                .flex_wrap()
                .center_y()
                .gap(6.0)
                .child(
                    ActionButton::new("Back")
                        .key(LENS_BACK)
                        .icon(&icons::CHEVRON_LEFT)
                        .on_press_tx(move |state: &mut State, tx| {
                            let (roadmap, frontier) = state
                                .analysis
                                .exploration
                                .as_ref()
                                .map(|e| (e.studio.return_to_roadmap, e.studio.reviewing_frontier))
                                .unwrap_or_default();
                            if roadmap {
                                super::intelligence::return_from_review(state, tx);
                            } else if frontier {
                                switch(StudioLesson::Result, super::products::REVIEW)(state, tx);
                            } else if has_questions {
                                switch(StudioLesson::Questions, NEXT_LENS)(state, tx);
                            } else {
                                switch(StudioLesson::Result, GUIDED_NEXT)(state, tx);
                            }
                        })
                        .build(kit, preferences, None),
                )
                .children(has_questions.then(|| dots(2, 3, kit)))
                .children(start_label.map(|label| {
                    ActionButton::new(label)
                        .key(START)
                        .finish(MetalFinish::Fractured)
                        .busy(exploration.starting())
                        .disabled(exploration.reading() || exploration.changing())
                        .on_press_tx(State::start_analysis_exploration)
                        .build(kit, preferences, None)
                })),
        )
}

pub(super) fn questions(
    snapshot: &AnalysisExploration,
    index: usize,
    finding: &Finding,
    width: f32,
    lens_focus: Option<&str>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut actions = Vec::new();
    let fields = &snapshot.context.observed_fields;
    if !fields.is_empty() {
        let field = snapshot
            .run
            .scope
            .target_field
            .as_deref()
            .and_then(|target| fields.iter().position(|f| f.name == target))
            .unwrap_or(0);
        actions.push(
            ActionButton::new("How complete is the field?")
                .key("analysis-question-fields")
                .icon(&icons::DATA)
                .on_press_tx(move |state: &mut State, tx| {
                    state.select_analysis_stage(Phase::Initialize, tx);
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.profile_field = field;
                        exploration.studio.profile_slide = Some(0);
                    }
                })
                .build(kit, preferences, None),
        );
    }
    let table = finding
        .chart
        .as_ref()
        .map(|chart| match chart.kind {
            ChartKind::Line => "How do values change?",
            ChartKind::Paired => "Which pairs differ?",
            ChartKind::Histogram => "Which ranges are most common?",
            _ => "How do the values compare?",
        })
        .or_else(|| {
            matches!(finding.data, Some(FindingData::Graph { .. }))
                .then_some("Which values are linked?")
        });
    if let Some(label) = table {
        actions.push(
            ActionButton::new(label)
                .key("analysis-question-table")
                .icon(&icons::STUDIO)
                .on_press_tx(|state: &mut State, tx| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.lesson = StudioLesson::Result;
                        exploration.studio.table = true;
                        focus_control(tx, "analysis-studio-table");
                    }
                })
                .build(kit, preferences, None),
        );
    }
    if let Some(step) = stage_findings(snapshot, Phase::Verify)
        .iter()
        .position(|(i, _)| *i == index)
    {
        actions.push(
            ActionButton::new("How many rows were checked?")
                .key("analysis-question-verify")
                .icon(&icons::SHIELD_CHECK)
                .on_press_tx(move |state: &mut State, tx| {
                    state.select_studio_finding(Phase::Verify, step, tx);
                    tx.scroll_to_y("analysis-exploration-scroll", 0.0);
                    tx.focus(Phase::Verify.key(), tx.focus_visible());
                })
                .build(kit, preferences, None),
        );
    }
    let source = node("Saved result".into(), theme::ACCENT, &icons::ROUTE, kit);
    rune::col()
        .gap(14.0)
        .min_w(0.0)
        .w_full()
        .child(lesson_heading("What can you explore next?", kit))
        .child(line("Choose a question about this saved result.", kit).wrap())
        .child(branches(source, actions, width, kit))
        .child(
            rune::row()
                .center_y()
                .w_full()
                .py(6.0)
                .child(
                    ActionButton::new("Back")
                        .key(RESULT)
                        .icon(&icons::CHEVRON_LEFT)
                        .on_press_tx(switch(StudioLesson::Result, QUESTIONS))
                        .build(kit, preferences, None),
                )
                .child(rune::spacer())
                .child(dots(1, 2 + usize::from(lens_focus.is_some()), kit))
                .child(rune::spacer())
                .child(lens_focus.map_or_else(
                    || rune::row().w(76.0),
                    |focus| open_lenses(NEXT_LENS, focus, preferences, kit),
                )),
        )
}
