//! BBK Laboratory. Prepare a reproducible command for the offline trainer or
//! inspect its JSON locally. No worker, checkpoint or session command runs here.

#[path = "bbk_lab/report.rs"]
mod report;
#[path = "bbk_lab/results.rs"]
mod results;

use std::sync::Arc;

use fleetworks_contracts::bbk::GameMode;
use rune::El;
use rune::FileDialogOptions;
use rune::Tx;
use rune_kit::Kit;
use rune_kit::SegmentedControl;

use self::report::Report;
use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::connection::RequestTask;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

const OBJECTIVES: [GameMode; 3] = [GameMode::Classic, GameMode::Discovery, GameMode::Control];
const PAIRS: [usize; 3] = [72, 36, 12];

fn index(mode: GameMode) -> usize {
    match mode {
        GameMode::Classic => 0,
        GameMode::Discovery => 1,
        GameMode::Control => 2,
    }
}

#[derive(Default)]
pub(crate) struct Lab {
    pub(crate) open: bool,
    results: bool,
    mode: GameMode,
    pairs: usize,
    squads: bool,
    copied: bool,
    report: Option<Box<Report>>,
    error: Option<&'static str>,
    request: Option<RequestTask>,
    lifetime: Arc<()>,
}

impl Lab {
    fn command(&self) -> String {
        let pairs = PAIRS[self.pairs];
        let squads = if self.squads { " --squads" } else { "" };
        format!(
            "target/agents/release/bbk-trainer benchmark-neural --mode-suite all --pairs {pairs}{squads} \
             --seed 79013 --variant cnn-gnn-gru-tcn --worker tools/bbk-trainer/neural/runner.py \
             --checkpoint workstation-models/models/bbk/fleetworks-moe.pt > bbk-matches.json"
        )
    }

    fn accept(&mut self, result: Result<Report, &'static str>) {
        self.request = None;
        match result {
            Ok(report) => {
                self.results = true;
                self.error = None;
                self.report = Some(Box::new(report));
            }
            Err(error) => self.error = Some(error),
        }
    }
}

fn choose(state: &mut State, tx: &mut Tx) {
    if state.fixture || state.bbk.lab.request.is_some() {
        return;
    }
    let epoch = state.connection.epoch;
    let origin = state.origin_revision();
    let lifetime = Arc::clone(&state.bbk.lab.lifetime);
    tx.open_file(
        FileDialogOptions {
            title: "Choose a BBK benchmark report".into(),
            ..Default::default()
        }
        .filter("JSON", &["json"]),
        move |state: &mut State, result, _| {
            let current = move |state: &State| {
                state.connection.epoch == epoch
                    && state.origin_revision() == origin
                    && state.bbk.lab.open
                    && Arc::ptr_eq(&lifetime, &state.bbk.lab.lifetime)
            };
            if !current(state) {
                return;
            }
            let path = match result {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(_) => {
                    state.bbk.lab.error =
                        Some("Could not open the file chooser. Try importing again.");
                    return;
                }
            };
            let Some((services, ui)) = state
                .services
                .as_ref()
                .and_then(|s| Some((s, s.ui.get()?.clone())))
            else {
                state.bbk.lab.error =
                    Some("File services are unavailable. Reopen the Laboratory and try again.");
                return;
            };
            state.bbk.lab.error = None;
            let task = services.runtime.spawn(async move {
                let result = report::read(&path).await;
                ui.update(move |state, _| {
                    if current(state) {
                        state.bbk.lab.accept(result);
                    }
                });
            });
            state.bbk.lab.request = Some(RequestTask(task.abort_handle()));
        },
    );
}

pub(crate) fn open_button(kit: &Kit, preferences: ViewPreferences) -> El {
    ActionButton::new("Laboratory")
        .key("bbk-lab-open")
        .icon(&icons::MODELS)
        .on_press_tx(|state: &mut State, tx| {
            if let Some(timeline) = &mut state.bbk.timeline {
                timeline.playing = false;
                state.bbk.lab.mode = timeline
                    .current()
                    .and_then(|turn| turn.end.environment.as_ref())
                    .map(|environment| environment.mode)
                    .unwrap_or_default();
            }
            state.bbk.lab.open = true;
            state.bbk.lab.results = false;
            tx.focus("bbk-lab-back", tx.focus_visible());
        })
        .build(kit, preferences, None)
}

fn row() -> El {
    rune::row().w_full().center_y().gap(8.0).flex_wrap()
}

fn panel(body: El, preferences: ViewPreferences) -> El {
    material::glass_panel(
        body.w_full()
            .min_w(0.0)
            .padding(14.0)
            .gap(10.0)
            .radius(12.0),
        preferences,
    )
}

fn fact(label: &str, value: impl Into<String>, kit: &Kit) -> El {
    row()
        .child(quiet(label, kit))
        .child(rune::spacer())
        .child(line(value, kit))
}

pub(crate) fn view(state: &State, kit: &Kit, preferences: ViewPreferences, width: f32) -> El {
    let lab = &state.bbk.lab;
    let back = if state.bbk.timeline.is_some() {
        "Replay"
    } else {
        "Sessions"
    };
    let mut header = row()
        .child(
            ActionButton::new(back)
                .key("bbk-lab-back")
                .icon(&icons::CHEVRON_LEFT)
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(|state: &mut State, tx| {
                    let lab = &mut state.bbk.lab;
                    lab.open = false;
                    lab.lifetime = Arc::default();
                    lab.request = None;
                    lab.error = None;
                    tx.focus("bbk-lab-open", tx.focus_visible());
                })
                .build(kit, preferences, None),
        )
        .child(
            SegmentedControl::new(&["Laboratory", "Results"], Some(usize::from(lab.results)))
                .label("BBK experiment")
                .fit()
                .on_pick(|state: &mut State, index, _| state.bbk.lab.results = index == 1)
                .build(kit),
        )
        .child(rune::spacer());
    if !lab.results {
        header = header.child(
            ActionButton::new(if lab.copied { "Copied" } else { "Copy command" })
                .key("bbk-lab-copy")
                .on_press_tx(|state: &mut State, tx| {
                    tx.copy(state.bbk.lab.command());
                    state.bbk.lab.copied = true;
                })
                .build(kit, preferences, None),
        );
    }
    header = header.child(
        ActionButton::new(if lab.request.is_some() {
            "Checking pairs…"
        } else if lab.error.is_some() {
            "Retry import"
        } else {
            "Import report"
        })
        .key("bbk-lab-import")
        .icon(&icons::SOURCES)
        .finish(MetalFinish::GoldCta)
        .disabled(state.fixture || lab.request.is_some())
        .on_press_tx(choose)
        .build(kit, preferences, None),
    );

    let mut body = rune::col()
        .key("bbk-laboratory")
        .gap(8.0)
        .child(header)
        .child(crate::bbk_timeline::replay_steps(3, kit));
    if let Some(error) = lab.error {
        body = body.child(line(error, kit).color(StatusTone::Warn.fg()).role("alert"));
        if lab.report.is_some() {
            body = body.child(quiet("Results still show the previous report.", kit));
        }
    }
    if let Some((name, turn)) = state
        .bbk
        .timeline
        .as_ref()
        .and_then(|t| Some((&t.name, t.current()?.turn)))
    {
        body = body.child(quiet(
            format!("Reference only · {name} · Turn {turn} · Saved game unchanged"),
            kit,
        ));
    }
    body = body.child(
        row()
            .child(
                heading(
                    if lab.results {
                        "Evaluation"
                    } else {
                        "Compare policies"
                    },
                    kit,
                )
                .role("heading"),
            )
            .child(rune::spacer())
            .child(
                SegmentedControl::new(&["Classic", "Discovery", "Control"], Some(index(lab.mode)))
                    .fit()
                    .label("Offline objective")
                    .on_pick(|state: &mut State, slot, _| state.bbk.lab.mode = OBJECTIVES[slot])
                    .build(kit),
            ),
    );
    if lab.results {
        if let Some(guide) = results::guided(state, width, kit) {
            if state.bbk.guide.open {
                return crate::views::scroll(guide, "bbk-lab-scroll");
            }
            body = body.child(guide);
        }
        body = body.child(results::view(lab, state.fixture, kit, preferences));
    } else {
        body = body.child(plan(lab, kit, preferences));
    }
    crate::views::scroll(body, "bbk-lab-scroll")
}

fn plan(lab: &Lab, kit: &Kit, preferences: ViewPreferences) -> El {
    let (question, measure) = match lab.mode {
        GameMode::Classic => ("Which policy wins more often?", "Wins per completed game"),
        GameMode::Discovery => (
            "Which policy reveals more of the board?",
            "Unique cells revealed / traversable cells",
        ),
        GameMode::Control => (
            "Who holds the center longer?",
            "Uncontested rounds / scoring rounds",
        ),
    };
    let policies = row()
        .child(heading("Planner", kit).color(StatusTone::Warn.fg()))
        .child(quiet("Deterministic baseline", kit))
        .child(rune::spacer())
        .child(heading("Fleetworks MoE", kit).color(StatusTone::Cyan.fg()))
        .child(quiet("Candidate", kit));
    let pairs = PAIRS[lab.pairs];
    let form = rune::col()
        .child(policies)
        .child(fact(
            "Rules",
            "V4 · Acting unit’s view · Shared turn limits",
            kit,
        ))
        .child(
            row()
                .child(quiet("Rosters", kit))
                .child(rune::spacer())
                .child(
                    SegmentedControl::new(
                        &["Mixed", "Balanced 2v2 / 3v3"],
                        Some(usize::from(lab.squads)),
                    )
                    .fit()
                    .label("Roster schedule")
                    .on_pick(|state: &mut State, index, _| {
                        state.bbk.lab.squads = index == 1;
                        state.bbk.lab.copied = false;
                    })
                    .build(kit),
                ),
        )
        .child(
            row()
                .child(quiet("Mirrored pairs", kit))
                .child(rune::spacer())
                .child(
                    SegmentedControl::new(&["72", "36", "12"], Some(lab.pairs))
                        .fit()
                        .label("Total mirrored pairs")
                        .on_pick(|state: &mut State, slot, _| {
                            state.bbk.lab.pairs = slot;
                            state.bbk.lab.copied = false;
                        })
                        .build(kit),
                ),
        )
        .child(fact(
            "Seed 79013",
            format!(
                "{} games · {} per objective · Both seats",
                pairs * 2,
                pairs * 2 / 3
            ),
            kit,
        ));
    rune::col().gap(12.0)
        .child(panel(rune::col().child(heading(question, kit)).child(line(measure, kit).color(StatusTone::Cyan.fg())), preferences))
        .child(panel(form, preferences))
        .child(heading("Run offline", kit))
        .child(line("Use Import report to open fleetworks-moe-matches.json from BBK-neural. For a new run, copy the command and run it at the repository root with the release trainer, Python environment and extracted workstation-models pack.", kit))
        .child(quiet("The command writes bbk-matches.json for all three objectives. Import it to review results. No model is trained or activated here.", kit))
}

pub(crate) fn seed(state: &mut State, scene: &str) -> bool {
    if !state.fixture || !matches!(scene, "laboratory" | "results") {
        return false;
    }
    state.bbk.lab = Lab {
        open: true,
        results: scene == "results",
        mode: GameMode::Discovery,
        report: Some(Box::new(report::fixture())),
        ..Lab::default()
    };
    true
}

#[cfg(test)]
#[path = "bbk_lab/tests.rs"]
mod tests;
