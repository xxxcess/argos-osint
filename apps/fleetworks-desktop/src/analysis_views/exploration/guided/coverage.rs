use super::*;
use crate::guided::review::{Item, Review, Surface};

pub(super) fn available(s: &AnalysisExploration, phase: Phase) -> bool {
    let source = &s.context;
    matches!(phase, Phase::Initialize | Phase::Explore)
        && source.rows_profiled > 0
        && !source.observed_fields.is_empty()
        && source
            .observed_fields
            .iter()
            .all(|f| f.missing <= source.rows_profiled)
        && stage_findings(s, phase).is_empty()
}

pub(super) fn page(
    e: &Exploration,
    s: &AnalysisExploration,
    phase: Phase,
    width: f32,
    kit: &Kit,
) -> El {
    let total = s.context.rows_profiled;
    let fields = &s.context.observed_fields;
    let rows = fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let present = total - f.missing;
            let percentage = 100.0 * present as f64 / total as f64;
            let number = super::super::profile::number;
            Item {
                id: i.to_string(),
                name: f.name.clone(),
                value: percentage,
                display: format!(
                    "{}%",
                    format!("{percentage:.2}")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                ),
                note: format!("{} of {} rows populated", number(present), number(total)),
                source: format!(
                    "{} · Revision {} · {} · {} populated · {} missing",
                    e.source_title,
                    s.run.scope.revision,
                    f.name,
                    number(present),
                    number(f.missing)
                ),
            }
        })
        .collect::<Vec<_>>();
    let stage = if phase == Phase::Initialize { 1 } else { 2 };
    let review = Review {
        surface: Surface::Studio,
        selection: &e.studio.guide,
        title: &e.source_title,
        lens: "Spectrum",
        stage,
        question: "Which fields can support a comparison?",
        instruction: "Check field coverage across the profiled rows before choosing a measure.",
        unit: "Populated rows · %",
        method: "Divide the number of populated values by the number of profiled rows.",
        caveat: "Missing values can affect comparisons between groups.",
        rows: &rows,
    };
    let live = Phase::current(&s.run);
    let next = Phase::ALL[stage + 1];
    let mut controls = rune::row().center_y().flex_wrap().gap(8.0);
    if phase == Phase::Initialize {
        controls = controls.child(button("review-back", "‹   Ingest", kit, |s, tx| {
            s.select_analysis_stage(Phase::Ingest, tx)
        }));
    }
    if next <= live {
        controls = controls.child(Surface::Studio.advance(
            "review-continue",
            &format!(
                "{}   →",
                if next == Phase::Explore {
                    s.run.lens.label()
                } else {
                    next.label()
                }
            ),
            kit,
            move |s, tx| navigate(s, next, tx),
        ));
    }
    review.page(width, kit, None, Some(controls))
}
