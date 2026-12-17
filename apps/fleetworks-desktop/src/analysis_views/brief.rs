//! A reading order shared by saved products, pinned investigations and live findings.
use fleetworks_contracts::analysis::{
    ChartData, ChartKind, Finding, FindingData, Lens, Verification,
};
use rune::El;
use rune_kit::Kit;

use super::{
    counts, heading, line, quiet, visuals, ActionButton, MetalFinish, State, ViewPreferences,
};
use crate::presentation::{lesson_heading, Chapter};

fn question(lens: Lens) -> &'static str {
    match lens {
        Lens::Spectrum => "What do the fields contain?",
        Lens::Sentinel => "Which records need a closer look?",
        Lens::Resolve | Lens::EntityLinkReview => "What evidence connects these records?",
        Lens::Nexus => "How are these items connected?",
        Lens::Ensemble => "How do the groups differ?",
        Lens::Pulse => "What pattern appears in sequence?",
        Lens::Oracle => "How did the prediction compare with the baseline?",
        Lens::ChangeInvestigation => "What changed between periods?",
        Lens::ModelReadiness => "Can we evaluate this model fairly?",
        _ => "What did the analysis find?",
    }
}

fn chart_cue(chart: &ChartData) -> String {
    let axis = chart
        .x_label
        .as_deref()
        .filter(|name| !name.trim().is_empty());
    match chart.kind {
        ChartKind::Paired => match &chart.comparison_labels {
            Some([a, b]) => format!(
                "Read each pair from {a} to {b}. Compare the same group across both periods."
            ),
            None => "Read each pair from the earlier value to the later one.".into(),
        },
        ChartKind::Histogram => format!(
            "Each bar counts records within one range of {}.",
            axis.unwrap_or("values")
        ),
        ChartKind::Line => format!(
            "Follow {} in order. A gap means a reading is missing.",
            axis.unwrap_or("the points")
        ),
        ChartKind::Points => format!(
            "Read each point against {}. Nearby points can represent different records.",
            axis.unwrap_or("its position")
        ),
        ChartKind::Dots => "Compare the positions of the dots on the same scale.".into(),
        ChartKind::Bars => "Select a bar to inspect the records behind it.".into(),
        _ => "Use the table to check individual values.".into(),
    }
}

pub(super) fn opening(finding: &Finding, lens: Lens, kit: &Kit) -> El {
    let lens = finding.lens.unwrap_or(lens);
    let prompt = match (finding.is_learned_analysis(), lens) {
        (true, Lens::Pulse) => "What might the next value be?",
        (true, Lens::Sentinel) => "Which values break the usual pattern?",
        (true, Lens::Resolve) => "Which possible links deserve a closer look?",
        _ => question(lens),
    };
    let mut body = rune::col()
        .key("analysis-brief-opening")
        .role("group")
        .label(prompt)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .min_w(0.0)
        .w_full()
        .gap(5.0)
        .child(lesson_heading(prompt, kit))
        .child(heading(&finding.title, kit).role("heading").wrap_anywhere());
    if let Some(input) = finding.coverage {
        if let Some(total) = input
            .total_rows
            .filter(|&total| input.rows_examined < total)
        {
            body = body
                .children(crate::visual_primitives::share_bar(
                    "analysis-brief-coverage",
                    "Rows in this source",
                    ["examined", "outside the analysis"],
                    input.rows_examined,
                    total,
                    kit,
                ))
                .child(
                    quiet(
                        format!(
                            "{} of {total} rows examined. The remaining rows may differ.",
                            input.rows_examined
                        ),
                        kit,
                    )
                    .wrap(),
                );
        }
    }
    let detail = counts::detail(finding, lens);
    if !detail.trim().is_empty() && detail != finding.title {
        body = body.child(line(detail, kit).wrap_anywhere());
    }
    body
}

pub(super) fn reading(finding: &Finding, table: bool, kit: &Kit) -> Option<El> {
    let cue = match (&finding.chart, &finding.data) {
        (Some(chart), _) if !chart.marks.is_empty() && !table => chart_cue(chart),
        (Some(chart), _) if !chart.marks.is_empty() => {
            "Select a value to see its supporting evidence.".into()
        }
        (_, Some(FindingData::Graph { .. })) => {
            "Select a link to inspect the shared fields.".into()
        }
        (_, Some(FindingData::Table { columns, .. })) => {
            let first = columns.first()?;
            format!("Start with {first}. Read across each row to compare the recorded fields.")
        }
        _ => return None,
    };
    Some(
        quiet(cue, kit)
            .key("analysis-brief-reading")
            .wrap_anywhere(),
    )
}

pub(super) fn closing(finding: &Finding, lens: Lens, selected: Option<usize>, kit: &Kit) -> El {
    let mut body = rune::col()
        .key("analysis-brief-closing")
        .w_full()
        .min_w(0.0)
        .gap(5.0);
    if let Some((chart, mark)) = finding
        .chart
        .as_ref()
        .and_then(|c| Some((c, c.marks.get(selected?)?)))
    {
        body = body.child(
            line(
                format!("Selected · {}", visuals::mark_description(mark, chart)),
                kit,
            )
            .wrap_anywhere(),
        );
    }
    let note = match finding.verification {
        Verification::Estimated => {
            "This is an estimate. Check the coverage before applying it to other records."
        }
        Verification::Inferred => {
            "This is a possible explanation. Check the source before treating it as established."
        }
        Verification::Rejected => "This finding failed verification.",
        Verification::Unsupported => "The available evidence does not support a conclusion.",
        _ => match finding.lens.unwrap_or(lens) {
            Lens::Resolve | Lens::EntityLinkReview => {
                "Shared values alone cannot establish that two rows refer to the same thing."
            }
            Lens::ChangeInvestigation | Lens::Pulse => {
                "A change alone cannot tell us what caused it."
            }
            Lens::ModelReadiness | Lens::Oracle => {
                "Check how evaluation records were separated from training records."
            }
            Lens::Ensemble => "Check the size of each group before comparing totals.",
            _ => "Use the source evidence to check which records support this result.",
        },
    };
    body = body.child(line(note, kit).wrap());
    for reason in &finding.limitations {
        body = body.child(quiet(reason, kit).wrap_anywhere());
    }
    if !finding.method.trim().is_empty() {
        body = body.child(quiet(format!("Method · {}", finding.method), kit).wrap_anywhere());
    }
    body
}

/// Use the same ordered finding indices as the selector. A page change
/// clears the previous mark and comparison in the existing product state.
pub(super) fn navigation(
    options: &[usize],
    current: usize,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if options.len() < 2 {
        return None;
    }
    let position = options.iter().position(|&index| index == current)?;
    let chapter = Chapter::at(options, position)?;
    let button = |label: &str, key: &str, target: Option<usize>, finish| {
        let index = target.and_then(|target| options.get(target)).copied();
        ActionButton::new(label)
            .key(key.to_owned())
            .finish(finish)
            .disabled(index.is_none())
            .on_press_tx(move |state: &mut State, tx| {
                if let Some(index) = index {
                    state.select_analysis_product_finding(index);
                    tx.scroll_into_view("analysis-brief-opening");
                    tx.focus("analysis-brief-opening", tx.focus_visible());
                }
            })
            .build(kit, preferences, None)
    };
    Some(
        rune::row()
            .key("analysis-brief-navigation")
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(button(
                "Previous finding",
                "analysis-brief-back",
                chapter.previous(),
                MetalFinish::Gunmetal,
            ))
            .child(button(
                "Next finding",
                "analysis-brief-next",
                chapter.next(),
                MetalFinish::GoldCta,
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reading_cues_follow_the_saved_axis_and_periods() {
        let mut chart = ChartData::new(ChartKind::Paired, "minutes", vec![]);
        assert!(chart_cue(&chart).contains("earlier"));
        chart.comparison_labels = Some(["May".into(), "June".into()]);
        assert!(chart_cue(&chart).contains("May to June"));
        chart.kind = ChartKind::Histogram;
        chart.x_label = Some("Arrival delay".into());
        assert!(chart_cue(&chart).contains("Arrival delay"));
        assert!(!chart_cue(&chart).contains("June"));
    }
}
