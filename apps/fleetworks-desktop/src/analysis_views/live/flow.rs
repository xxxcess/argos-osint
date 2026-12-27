//! Receipt-driven execution strip. A pulse means active work, never throughput.
//! Only the seven outer arcs encode state. The inner dots are a decorative mesh.
use std::f32::consts::FRAC_PI_2;
use std::f32::consts::PI;
use std::f32::consts::TAU;

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use rune::Color;
use rune::Easing;
use rune::El;
use rune::LoopSpec;
use rune::Shape;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::analysis_views;
use crate::theme;
use crate::theme::StatusTone;
use crate::views;

const SIZE: f32 = 100.0;
const MID: f32 = SIZE / 2.0;

fn stage_state(receipts: &[StageReceipt], stage: Stage) -> StageStatus {
    receipts
        .iter()
        .rev()
        .find(|r| r.stage == stage)
        .map_or(StageStatus::Pending, |r| r.status)
}

fn active_stage(status: RunStatus, receipts: &[StageReceipt]) -> Option<Stage> {
    if status != RunStatus::Running {
        return None;
    }
    Stage::ALL
        .into_iter()
        .find(|&s| stage_state(receipts, s) == StageStatus::Running)
}

fn source_label(selection: Option<&SelectionReceipt>) -> &'static str {
    match selection
        .filter(|s| s.schema_version == 1)
        .map(|s| s.producer)
    {
        Some(SelectionProducer::NeuralPolicy) => "Neural selection",
        Some(SelectionProducer::FindingsContinuation) => "Prior findings",
        Some(SelectionProducer::DeterministicRule) => "Rule selection",
        _ => "Dataset",
    }
}

// The two wings stretch independently. The centre remains a square, even in
// a narrow inspector. Use one bounded render-clock track per moving wing.
fn wing(inlet: bool, color: Color, moving: bool) -> El {
    let mut paths = Shape::new().view_box(240.0, SIZE);
    for lane in [-1.0_f32, 1.0] {
        for spread in [0.7, 1.0] {
            let points = (0..=24_u16)
                .map(|i| {
                    let t = f32::from(i) / 24.0;
                    let x = if inlet {
                        4.0 + 236.0 * t
                    } else {
                        236.0 * (1.0 - t)
                    };
                    let wave = (TAU * t).sin() * (PI * t).sin();
                    let y = 25.0 * (1.0 - t) + 6.0 * t + 9.0 * wave * spread;
                    [x, MID + lane * y * spread]
                })
                .collect::<Vec<_>>();
            paths = paths.stroke(points, 1.0, color.alpha(0.34));
        }
    }
    paths = paths.stroke([[4.0, MID], [236.0, MID]], 1.0, color.alpha(0.54));
    let x = if inlet { 4.0 } else { 236.0 };
    for y in [25.0, MID, 75.0] {
        paths = paths.stroke([[x, y], [x + 0.1, y]], 4.0, color);
    }
    let mut pane = rune::el()
        .grow(1.0)
        .min_w(0.0)
        .h(SIZE)
        .clip_rounded(0.0)
        .child(rune::canvas(paths).w_full().h(SIZE));
    if moving {
        let pulse = rune::el()
            .absolute(0.0, MID - 1.5)
            .w_frac(0.25)
            .h(3.0)
            .radius(1.5)
            .linear_gradient(
                FRAC_PI_2,
                [
                    (0.0, Color::TRANSPARENT),
                    (0.85, color),
                    (1.0, Color::TRANSPARENT),
                ],
            )
            .looping(LoopSpec::slide(2.6, [-1.0, 0.0], [4.0, 0.0]).easing(Easing::LINEAR));
        pane = pane.child(pulse);
    }
    pane
}

// Model a tilted latitude mesh using a fixed number of short, round strokes.
// No layout nodes, timers or observers are allocated per row or finding.
fn globe(cool: Color, warm: Color) -> Shape {
    let mut mesh = Shape::new();
    for band in -5_i16..=5 {
        let v = f32::from(band) / 6.0;
        let radius = (1.0 - v * v).sqrt();
        for i in 0..15_u16 {
            let angle = PI * (f32::from(i) / 14.0 - 0.5);
            let x = radius * angle.sin();
            let y = v * 0.94 + radius * angle.cos() * 0.32;
            let point = [MID + 33.0 * x - 12.0 * y, MID + 12.0 * x + 33.0 * y];
            let color = if band == 2 || band == -3 { warm } else { cool };
            mesh = mesh.stroke(
                [point, [point[0] + 0.15, point[1]]],
                1.7,
                color.alpha(0.35 + 0.6 * angle.cos()),
            );
        }
    }
    mesh
}

fn halo(receipts: &[StageReceipt], kit: &Kit) -> Shape {
    let mut arcs = Shape::new();
    let span = TAU / Stage::ALL.len() as f32;
    let mut start = -FRAC_PI_2;
    for stage in Stage::ALL {
        let state = stage_state(receipts, stage);
        let color = match state {
            StageStatus::Pending => kit.c.layer_02,
            StageStatus::Complete => StatusTone::Cyan.fg(),
            StageStatus::Running => theme::hex(theme::MOLTEN_ACCENT),
            _ => analysis_views::stage_tone(state).fg(),
        };
        let points = (0..=10_u16)
            .map(|i| {
                let angle = start + 0.04 + (span - 0.08) * f32::from(i) / 10.0;
                [MID + 43.0 * angle.cos(), MID + 43.0 * angle.sin()]
            })
            .collect::<Vec<_>>();
        let width = if state == StageStatus::Running {
            3.5
        } else {
            2.0
        };
        arcs = arcs.stroke(points, width, color);
        start += span;
    }
    arcs
}

pub(super) fn view(
    run: &AnalysisRun,
    selection: Option<&SelectionReceipt>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let stage = active_stage(run.status, &run.receipts);
    let moving = stage.is_some() && !preferences.reduced_motion;
    let cyan = StatusTone::Cyan.fg();
    let gold = theme::hex(theme::MOLTEN_ACCENT);
    let mut sphere = rune::canvas(globe(cyan, gold))
        .absolute(0.0, 0.0)
        .size(SIZE, SIZE);
    if moving {
        sphere = sphere.looping(LoopSpec::rotation(22.0));
    }
    let mut picture = rune::row().w_full().min_w(0.0).center_y().a11y_hidden();
    if !preferences.matte() {
        picture = picture.radial_gradient(
            [0.5, 0.5],
            [155.0, 60.0],
            [(0.0, cyan.alpha(0.10)), (1.0, Color::TRANSPARENT)],
        );
    }
    let core = rune::el().size(SIZE, SIZE).child(sphere).child(
        rune::canvas(halo(&run.receipts, kit))
            .absolute(0.0, 0.0)
            .size(SIZE, SIZE),
    );
    picture = picture
        .child(wing(true, cyan, moving))
        .child(core)
        .child(wing(
            false,
            if run.findings.is_empty() {
                kit.c.text_muted
            } else {
                gold
            },
            moving && !run.findings.is_empty(),
        ));
    let label = stage.map_or_else(|| run.status.label(), Stage::label);
    let caption = rune::row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .child(views::quiet(source_label(selection), kit))
        .child(views::line(label, kit))
        .child(views::quiet(
            views::count_label(run.findings.len() as u64, "finding"),
            kit,
        ));
    rune::col()
        .key("analysis-evidence-flow")
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .child(picture)
        .child(caption)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_current_running_receipts_enable_activity() {
        let running = StageReceipt::new(Stage::Extract, StageStatus::Running);
        assert_eq!(
            active_stage(RunStatus::Running, std::slice::from_ref(&running)),
            Some(Stage::Extract)
        );
        assert_eq!(
            active_stage(RunStatus::Failed, std::slice::from_ref(&running)),
            None
        );
        let done = StageReceipt::new(Stage::Extract, StageStatus::Complete);
        assert_eq!(active_stage(RunStatus::Running, &[running, done]), None);
        assert_eq!(active_stage(RunStatus::Running, &[]), None);
    }

    #[test]
    fn unsupported_selection_versions_do_not_claim_inference() {
        let mut r = SelectionReceipt::new(SelectionProducer::NeuralPolicy);
        assert_eq!(source_label(Some(&r)), "Neural selection");
        r.schema_version = 2;
        assert_eq!(source_label(Some(&r)), "Dataset");
    }
}
