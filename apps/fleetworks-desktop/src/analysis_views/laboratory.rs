//! Discover the supported lenses for the current saved dataset revision.

use fleetworks_contracts::analysis::{
    AnalysisRun, DatasetRef, Finding, Lens, ProductStatus, RunMode, RunStatus, StageStatus,
};
use rune::El;
use rune_kit::Kit;

use super::{
    avatar, back_button, counts, heading, icons, identity, panel, profile_summary, quiet,
    ui_components, verification_signal, ActionButton, Load, MetalFinish, State, StatusTone,
    ViewPreferences,
};

const LENSES: [Lens; 7] = [
    Lens::Spectrum,
    Lens::Pulse,
    Lens::Ensemble,
    Lens::Nexus,
    Lens::Resolve,
    Lens::Sentinel,
    Lens::Oracle,
];

pub(super) fn entry(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Laboratory")
        .key("analysis-profile-analyze")
        .icon(&icons::APPS)
        .finish(MetalFinish::Gunmetal)
        .disabled(!state.analysis_supported() || state.analysis.scope.is_none())
        .on_press_tx(|state: &mut State, tx| {
            state.analysis.show_all_products = true;
            tx.scroll_to_y("analysis-data-scroll", 0.0);
            tx.focus("analysis-data-back", tx.by_keys() || tx.focus_visible());
        })
        .build(kit, preferences, None)
}

pub(super) fn view(
    state: &State,
    dataset: &DatasetRef,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let header = rune::row()
        .gap(10.0)
        .flex_wrap()
        .center_y()
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(crate::presentation::lesson_heading("Laboratory", kit).role("heading"))
                .child(
                    quiet(
                        "Explore the lenses available for this dataset revision.",
                        kit,
                    )
                    .wrap(),
                ),
        )
        .child(back_button(
            "Back to products",
            "analysis-data-back",
            |state, tx| {
                state.analysis.show_all_products = false;
                tx.scroll_into_view("analysis-profile-analyze");
                tx.focus(
                    "analysis-profile-analyze",
                    tx.by_keys() || tx.focus_visible(),
                );
            },
            preferences,
            kit,
        ));
    let source = panel(
        rune::row()
            .w_full()
            .center_y()
            .flex_wrap()
            .gap(12.0)
            .child(avatar(&icons::DATA, kit))
            .child(
                rune::col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(heading(&dataset.title, kit).wrap_anywhere())
                    .child(
                        quiet(
                            format!(
                                "{} · Revision {}",
                                profile_summary(dataset),
                                dataset.revision
                            ),
                            kit,
                        )
                        .wrap_anywhere(),
                    ),
            )
            .child(
                ActionButton::new("Run all lenses")
                    .key("analysis-laboratory-run-all")
                    .icon(&icons::APPS)
                    .finish(MetalFinish::Gunmetal)
                    .disabled(!state.laboratory_full_run_available())
                    .on_press_tx(State::open_laboratory_run_all)
                    .build(kit, preferences, None),
            ),
        preferences,
    );
    let run = state.analysis.run.as_ref().filter(|run| {
        state.analysis.scope.as_ref() == Some(&run.scope)
            && run.scope.dataset == dataset.key
            && run.scope.revision == dataset.revision
    });
    let mut catalog = rune::col()
        .gap(8.0)
        .w_full()
        .min_w(0.0)
        .role("list")
        .label("Lenses");
    let per_row = if width < 760.0 { 1 } else { 2 };
    for lenses in LENSES.chunks(per_row) {
        let mut row = rune::row().w_full().min_w(0.0).gap(8.0);
        for &lens in lenses {
            row = row.child(lens_tile(state, lens, run, preferences, kit));
        }
        if lenses.len() < per_row {
            if let Some(run) = run {
                row = row.child(receipt_tile(run, preferences, kit));
            } else {
                row = row.child(rune::el().grow(1.0));
            }
        }
        catalog = catalog.child(row);
    }
    if per_row == 1 {
        catalog = catalog.children(run.map(|run| receipt_tile(run, preferences, kit)));
    }
    rune::col()
        .key("analysis-laboratory")
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .child(header)
        .child(source)
        .child(catalog)
        .children(run.and_then(|run| featured(run, preferences, kit)))
}

fn lens_tile(
    state: &State,
    lens: Lens,
    run: Option<&AnalysisRun>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let (glyph, purpose, requirements) = identity(lens);
    let selection = state.analysis.product(lens);
    let reason = selection.map_or(requirements, |product| product.reason.as_str());
    let status = if let Some(finding) = run.and_then(|run| recorded_finding(run, lens)) {
        let (icon, tone) = verification_signal(finding.verification);
        ui_components::status_pill(finding.verification.label(), Some(icon), tone, kit)
    } else if let Some(run) = run.filter(|run| run.lens == lens && run.mode != RunMode::Full) {
        super::run_status(run.status, kit)
    } else if state.analysis.published_product(lens).is_some() {
        ui_components::status_pill("Published", Some(&icons::CHECK), StatusTone::Ok, kit)
    } else if let Some(product) = selection {
        let tone = match product.status {
            ProductStatus::Recommended | ProductStatus::Available => StatusTone::Info,
            ProductStatus::Unsupported | ProductStatus::NeedsInput => StatusTone::Warn,
            _ => StatusTone::Neutral,
        };
        ui_components::status_pill(product.status.label(), None, tone, kit)
    } else {
        let status = match &state.analysis.workspace {
            Load::Ready(profile) if profile.status == RunStatus::Completed => "No recorded result",
            Load::Failed(_) => "Profile unavailable",
            _ => "Awaiting profile",
        };
        ui_components::status_pill(status, None, StatusTone::Neutral, kit)
    };
    panel(
        rune::row()
            .key(format!("analysis-choose-{}", lens.id()))
            .role("listitem")
            .min_w(0.0)
            .center_y()
            .flex_wrap()
            .gap(9.0)
            .child(avatar(glyph, kit))
            .child(
                rune::col()
                    .min_w(0.0)
                    .grow(1.0)
                    .gap(4.0)
                    .child(heading(lens.label(), kit).wrap())
                    .child(quiet(purpose, kit).wrap()),
            )
            .child(status.help(reason))
            .child(
                ActionButton::icon_only(format!("Open {}", lens.label()), &icons::CHEVRON_RIGHT)
                    .key(format!("analysis-choose-{}-open", lens.id()))
                    .disabled(!state.analysis_supported() || state.analysis.scope.is_none())
                    .on_press_tx(move |state: &mut State, tx| {
                        state.open_analysis_product(lens, false, tx);
                    })
                    .build(kit, preferences, None)
                    .description(format!("{} · {reason}", lens.label())),
            ),
        preferences,
    )
    .grow(1.0)
}

fn recorded_finding(run: &AnalysisRun, lens: Lens) -> Option<&Finding> {
    run.findings.iter().rev().find(|finding| {
        finding.lens == Some(lens)
            || (finding.lens.is_none() && run.mode != RunMode::Full && run.lens == lens)
    })
}

fn receipt_tile(run: &AnalysisRun, preferences: ViewPreferences, kit: &Kit) -> El {
    let complete = run
        .receipts
        .iter()
        .filter(|receipt| receipt.status == StageStatus::Complete)
        .count();
    panel(
        rune::col()
            .key("analysis-laboratory-receipts")
            .gap(4.0)
            .child(heading("Stage receipts", kit))
            .child(quiet("Open a lens to inspect its plan and source.", kit).wrap())
            .child(
                quiet(
                    format!(
                        "{complete} of {} recorded stages complete",
                        run.receipts.len()
                    ),
                    kit,
                )
                .wrap(),
            ),
        preferences,
    )
    .grow(1.0)
}

fn featured(run: &AnalysisRun, preferences: ViewPreferences, kit: &Kit) -> Option<El> {
    let lens = run.lens;
    let finding = recorded_finding(run, lens)?;
    let (icon, tone) = verification_signal(finding.verification);
    Some(panel(
        rune::row()
            .key("analysis-laboratory-finding")
            .w_full()
            .center_y()
            .gap(12.0)
            .flex_wrap()
            .child(
                rune::col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(5.0)
                    .child(heading(format!("{} · {}", lens.label(), finding.title), kit).wrap())
                    .child(quiet(counts::detail(finding, lens), kit).wrap())
                    .child(ui_components::status_pill(
                        finding.verification.label(),
                        Some(icon),
                        tone,
                        kit,
                    )),
            )
            .child(
                ActionButton::new(format!("Open {}", lens.label()))
                    .key("analysis-laboratory-featured-open")
                    .icon(&icons::CHEVRON_RIGHT)
                    .finish(MetalFinish::GoldCta)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.open_analysis_product(lens, false, tx)
                    })
                    .build(kit, preferences, None),
            ),
        preferences,
    ))
}
