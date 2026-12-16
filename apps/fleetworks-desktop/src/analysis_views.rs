//! Dataset import, the shared analytical app surface, and evidence review.

use std::collections::BTreeSet;

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProduct;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_COLUMNS;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_TOTALS;
use fleetworks_workstation::native::ProductBuildAction;
use rune::Cx;
use rune::El;
use rune::Icon;
use rune_kit::Kit;
use rune_kit::SegmentedControl;
use rune_kit::Select;

use crate::accessibility::ViewPreferences;
use crate::analysis;
use crate::analysis::DataPage;
use crate::analysis::FieldRole;
use crate::analysis::ProductView;
use crate::app::Load;
use crate::app::State;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::presentation::comparison;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::count_with_total;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

mod brief;
pub(crate) mod build;
mod counts;
mod exploration;
mod guide;
pub(crate) mod visuals;

fn identity(lens: Lens) -> (&'static Icon, &'static str, &'static str) {
    match lens {
        Lens::Spectrum => (&icons::MODELS, "Column profiles", "Tabular records"),
        Lens::Sentinel => (
            &icons::SHIELD_CHECK,
            "Data quality",
            "Gaps, duplicates, outliers",
        ),
        Lens::Resolve => (&icons::SOURCES, "Record matching", "Shared attributes"),
        Lens::Nexus => (&icons::BRAIN, "Relationships", "Links, neighbors, paths"),
        Lens::Ensemble => (&icons::ROLES, "Group comparisons", "Group field"),
        Lens::Pulse => (&icons::STOPWATCH, "Sequence patterns", "Ordered field"),
        Lens::Oracle => (&icons::OBSERVE, "Prediction checks", "Labeled target"),
        Lens::ChangeInvestigation => (
            &icons::STOPWATCH,
            "Trend and group contributions",
            "Date, group, and numeric measure",
        ),
        Lens::EntityLinkReview => (
            &icons::BRAIN,
            "Identity and relationship evidence",
            "Shared attributes",
        ),
        Lens::ModelReadiness => (
            &icons::SHIELD_CHECK,
            "Target, split, and baseline checks",
            "Labeled target",
        ),
        _ => (&icons::APPS, "Dataset analysis", "Dataset"),
    }
}

fn panel(body: El, preferences: ViewPreferences) -> El {
    material::lesson_panel(
        body.w_full().min_w(0.0).padding(10.0).radius(8.0),
        preferences,
    )
}

fn avatar(icon: &'static Icon, kit: &Kit) -> El {
    rune::row()
        .size(40.0, 40.0)
        .center()
        .radius(20.0)
        .fill(kit.c.surface_base)
        .border(1.0, StatusTone::Accent.border())
        .child(
            rune::icon(icon, 18.0)
                .color(StatusTone::Accent.fg())
                .a11y_hidden(),
        )
}

fn glyph_label(icon: &'static Icon, label: El, kit: &Kit) -> El {
    rune::row()
        .gap(6.0)
        .center_y()
        .min_w(0.0)
        .child(rune::icon(icon, 15.0).color(kit.c.text_muted).a11y_hidden())
        .child(label.min_w(0.0))
}

fn lens_row(
    state: &State,
    lens: Lens,
    prefix: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let (icon, purpose, requires) = identity(lens);
    let ready_scope = state.analysis.scope.as_ref();
    let resuming = state.analysis.current_run(lens).is_some();
    let requirement =
        if let Some(reason) = ready_scope.and_then(|scope| analysis::prerequisite(lens, scope)) {
            reason
        } else {
            requires
        };
    panel(
        rune::row()
            .role("listitem")
            .key(format!("{prefix}-{}", lens.id()))
            .min_w(0.0)
            .gap(9.0)
            .center_y()
            .child(avatar(icon, kit))
            .child(
                rune::col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(heading(lens.label(), kit))
                    .child(quiet(format!("{purpose} · {requirement}"), kit).wrap()),
            )
            .child(
                ActionButton::new(if resuming { "Resume" } else { "Open" })
                    .key(format!("{prefix}-{}-open", lens.id()))
                    .icon(&icons::CHEVRON_RIGHT)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.open_analysis_product(lens, false, tx)
                    })
                    .build(kit, preferences, None),
            ),
        preferences,
    )
}

pub(crate) fn source_analyze(
    key: DatasetKey,
    id: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    ActionButton::new("Analyze")
        .key(id)
        .icon(&icons::OBSERVE)
        .on_press_tx(move |state: &mut State, tx| state.open_analysis_profile(key.clone(), tx))
        .build(kit, preferences, None)
}

fn status_retry(
    id: &str,
    error: &str,
    label: &str,
    retry: fn(&mut State),
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    rune::col()
        .key(id)
        .gap(6.0)
        .w_full()
        .child(glyph_label(
            &icons::ALERT,
            line(error, kit).role("alert").wrap(),
            kit,
        ))
        .child(
            ActionButton::new(label)
                .icon(&icons::REFRESH)
                .key(format!("{id}-retry"))
                .on_press(retry)
                .build(kit, preferences, None),
        )
}

fn back_button(
    label: &str,
    key: &str,
    action: fn(&mut State, &mut rune::Tx),
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    ActionButton::new(label)
        .key(key)
        .icon(&icons::CHEVRON_LEFT)
        .on_press_tx(action)
        .build(kit, preferences, None)
}

pub(crate) fn data_page(state: &State, cx: &Cx<State>, kit: &Kit, layers: &mut Vec<El>) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let content = match state.analysis.data {
        Some(DataPage::Import) => import_page(state, preferences, kit),
        Some(DataPage::Profile) => {
            if let Some(journey) = exploration::page(state, cx, preferences, kit, layers) {
                return journey;
            }
            profile_page(state, cx, preferences, kit)
        }
        Some(DataPage::OpeningJob) => opening_job(state, preferences, kit),
        Some(DataPage::Lens(lens)) => {
            let compact = cx
                .layout_size("page-content")
                .is_some_and(|size| size[0] < 740.0);
            lens_page(state, lens, compact, preferences, kit, layers)
        }
        None => return crate::data_catalog::view(state, preferences, kit),
    };
    crate::views::scroll(content, "analysis-data-scroll")
}

fn data_header(
    state: &State,
    title: &str,
    icon: &'static Icon,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    rune::row()
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .w_full()
        .child(back_button(
            state.analysis_data_back_label(),
            "analysis-data-back",
            State::close_analysis_data,
            preferences,
            kit,
        ))
        .child(glyph_label(icon, heading(title, kit).role("heading"), kit))
}

fn source_kind(key: &DatasetKey) -> (&'static Icon, &'static str) {
    match key {
        DatasetKey::Actors => (&icons::ROLES, "Actor catalog"),
        DatasetKey::Bbk { session_id: None } => (&icons::BBK, "BBK sessions"),
        DatasetKey::Bbk {
            session_id: Some(_),
        } => (&icons::BBK, "BBK game"),
        DatasetKey::Csv { .. } => (&icons::PAPERCLIP, "CSV"),
        _ => (&icons::DATA, "Dataset"),
    }
}

fn profile_summary(profile: &DatasetRef) -> String {
    let source = source_kind(&profile.key).1;
    let fields = count_label(profile.fields.len() as u64, "field");
    match profile.row_count {
        Some(rows) => format!("{source} · {fields} · {}", count_label(rows, "record")),
        None => format!("{source} · {fields}"),
    }
}

const DELIMITERS: [CsvDelimiter; 4] = [
    CsvDelimiter::Auto,
    CsvDelimiter::Comma,
    CsvDelimiter::Tab,
    CsvDelimiter::Semicolon,
];

fn import_page(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let csv = &state.analysis.csv;
    let selected = DELIMITERS
        .iter()
        .position(|value| value == &csv.delimiter)
        .unwrap_or(0);
    let name = csv
        .path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let mut options = rune::col()
        .key("analysis-import-options")
        .min_w(0.0)
        .gap(10.0)
        .child(quiet("UTF-8 CSV or TSV · Header row required · 1 GiB max", kit).wrap())
        .child(
            rune::row()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    ActionButton::new(if name.is_some() {
                        "Choose another file"
                    } else {
                        "Choose file"
                    })
                    .key("analysis-choose-csv")
                    .icon(&icons::PAPERCLIP)
                    .disabled(csv.uploading)
                    .on_press_tx(State::choose_analysis_csv)
                    .build(kit, preferences, None),
                )
                .children(name.map(|name| {
                    line(name, kit)
                        .key("analysis-selected-csv")
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere()
                })),
        )
        .child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .center_y()
                .child(glyph_label(&icons::COMMAND, quiet("Delimiter", kit), kit))
                .child(
                    SegmentedControl::new(&["Auto", "Comma", "Tab", "Semicolon"], Some(selected))
                        .label("CSV delimiter")
                        .fit()
                        .on_pick(|state: &mut State, index, _| {
                            state.set_analysis_delimiter(DELIMITERS[index]);
                        })
                        .build(kit),
                ),
        );
    let preview_status = match &csv.headers {
        Load::Ready(headers) => Some(glyph_label(
            &icons::MODELS,
            quiet(
                format!("{} detected", count_label(headers.len() as u64, "column")),
                kit,
            ),
            kit,
        )),
        Load::Loading => Some(quiet("Reading file headers…", kit).role("status")),
        Load::Failed(error) => Some(quiet(error, kit).role("status").wrap_anywhere()),
        _ => None,
    };
    options = options.children(preview_status).child(
        ActionButton::new(if csv.uploading {
            "Ingesting…"
        } else {
            "Ingest"
        })
        .key("analysis-import-submit")
        .icon(&icons::PLUS)
        .finish(MetalFinish::Fractured)
        .busy(csv.uploading)
        .disabled(csv.path.is_none())
        .on_press(State::submit_analysis_csv)
        .build(kit, preferences, None),
    );
    if csv.uploading {
        options = options.child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .center_y()
                .child(
                    glyph_label(
                        &icons::STOPWATCH,
                        quiet("Validating file…", kit).role("status"),
                        kit,
                    )
                    .key("analysis-import-progress"),
                )
                .child(
                    ActionButton::new("Cancel import")
                        .key("analysis-import-cancel")
                        .finish(MetalFinish::Gunmetal)
                        .on_press_tx(State::cancel_analysis_csv)
                        .build(kit, preferences, None),
                ),
        );
    }
    if let Some(error) = &csv.error {
        options = options.child(glyph_label(
            &icons::ALERT,
            line(error, kit)
                .role("alert")
                .key("analysis-import-error")
                .shrink()
                .wrap_anywhere(),
            kit,
        ));
    }
    if let Load::Ready(headers) = &csv.headers {
        options = options.child(field_chips(headers, kit));
        let products = fleetworks_contracts::analysis::tentative_products(headers);
        if !products.is_empty() {
            options = options
                .child(heading("Possible products", kit).role("heading"))
                .child(
                    product_list("analysis-product-list").children(
                        products
                            .iter()
                            .map(|product| product_row(None, product, preferences, kit)),
                    ),
                );
        }
    }
    rune::col()
        .key("analysis-import")
        .w_full()
        .gap(9.0)
        .child(data_header(
            state,
            "Ingest CSV",
            &icons::PAPERCLIP,
            preferences,
            kit,
        ))
        .child(panel(options, preferences))
}

fn field_chips(fields: &[String], kit: &Kit) -> El {
    fields
        .iter()
        .fold(rune::row().gap(5.0).flex_wrap().w_full(), |row, field| {
            row.child(
                quiet(field.clone(), kit)
                    .max_w(280.0)
                    .min_w(0.0)
                    .shrink()
                    .px(5.0)
                    .py(2.0)
                    .radius(4.0)
                    .fill(kit.c.layer_02)
                    .wrap_anywhere(),
            )
        })
}

fn product_signal(status: ProductStatus) -> (&'static str, StatusTone) {
    match status {
        ProductStatus::Tentative => ("Tentative", StatusTone::Neutral),
        ProductStatus::Checking => ("Checking", StatusTone::Accent),
        ProductStatus::Available => ("Available", StatusTone::Ok),
        ProductStatus::Recommended => ("Recommended", StatusTone::Accent),
        ProductStatus::NeedsInput => ("Needs input", StatusTone::Warn),
        _ => ("Unavailable", StatusTone::Neutral),
    }
}

fn product_list(key: &'static str) -> El {
    rune::col().key(key).role("list").w_full().gap(6.0)
}

fn product_row(
    state: Option<&State>,
    product: &DatasetProduct,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let lens = product.lens;
    let ready = state.is_some_and(|state| state.analysis.published_product(lens).is_some());
    let (status, tone) = if ready {
        ("Ready", StatusTone::Ok)
    } else {
        product_signal(product.status)
    };
    let mut row = rune::row()
        .key(format!("analysis-product-{}", lens.id()))
        .role("listitem")
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(8.0)
        .flex_wrap()
        .child(avatar(identity(lens).0, kit))
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    rune::row()
                        .gap(6.0)
                        .flex_wrap()
                        .center_y()
                        .child(heading(product.title.clone(), kit).wrap())
                        .child(
                            ui_components::status_pill(status, None, tone, kit)
                                .key(format!("analysis-product-{}-status", lens.id())),
                        ),
                )
                .child(quiet(counts::reason(&product.reason), kit).wrap()),
        );
    if let Some(state) = state {
        let slot = ProductBuildAction::Lens(lens);
        let tracked = state
            .analysis
            .builds
            .attempt(state.analysis.scope.as_ref(), slot);
        let resuming = state.analysis.current_run(lens).is_some();
        if state.product_build_supported()
            && (tracked.is_some()
                || (state.analysis.profile_completed()
                    && !lens.requires_target()
                    && matches!(
                        product.status,
                        ProductStatus::Available | ProductStatus::Recommended
                    )))
        {
            row = row.child(build::button(
                state,
                slot,
                format!("Build {}", product.title.to_lowercase()),
                preferences,
                kit,
            ));
        }
        let action = if ready {
            Some(if tracked.is_some() {
                "View latest product"
            } else {
                "View product"
            })
        } else {
            match product.status {
                ProductStatus::Recommended | ProductStatus::Available => Some("Open"),
                ProductStatus::NeedsInput => Some("Configure"),
                _ => None,
            }
        };
        if let Some(label) = action {
            row = row.child(
                ActionButton::new(label)
                    .key(format!("analysis-product-{}-open", lens.id()))
                    .icon(&icons::CHEVRON_RIGHT)
                    .finish(MetalFinish::Gunmetal)
                    .on_press_tx(move |state: &mut State, tx| {
                        if ready {
                            state.open_published_product(lens, tx);
                        } else {
                            state.open_analysis_product(lens, !resuming, tx);
                        }
                    })
                    .build(kit, preferences, None),
            );
        }
    }
    panel(row, preferences)
}

fn studio_products(
    state: &State,
    products: &[DatasetProduct],
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    // A matching plan and product share one card. Keep independent attempts
    // visible because their retry and resume actions belong to distinct slots.
    let builds = &state.analysis.builds;
    let scope = state.analysis.scope.as_ref();
    let combined = match &builds.recommendation {
        Load::Ready(Some(plan))
            if state.product_build_supported()
                && state.analysis.profile_completed()
                && builds.history_error.is_none()
                && builds
                    .attempt(scope, ProductBuildAction::Recommended)
                    .is_none()
                && builds
                    .attempt(scope, ProductBuildAction::Lens(plan.config.lens))
                    .is_none()
                && state.analysis.published_product(plan.config.lens).is_none()
                && state.analysis.current_run(plan.config.lens).is_none()
                && products.iter().any(|product| {
                    product.status == ProductStatus::Recommended && product.lens == plan.config.lens
                }) =>
        {
            Some(plan.config.lens)
        }
        _ => None,
    };
    let recommended = products.iter().filter(|product| {
        product.status == ProductStatus::Recommended && Some(product.lens) != combined
    });
    let mut other = products
        .iter()
        .filter(|product| product.status != ProductStatus::Recommended)
        .filter(|product| {
            product.status != ProductStatus::Unsupported
                || state.analysis.published_product(product.lens).is_some()
        })
        .peekable();
    let sections = rune::col()
        .gap(8.0)
        .w_full()
        .min_w(0.0)
        .child(heading("Recommended products", kit).role("heading"))
        .child(
            product_list("analysis-product-list")
                .child(build::recommendation(state, combined, preferences, kit))
                .children(
                    recommended.map(|product| product_row(Some(state), product, preferences, kit)),
                ),
        );
    if other.peek().is_none() {
        return sections;
    }

    let expanded = state.analysis.other_products_expanded;
    let mut disclosure = rune::col().gap(6.0).child(disclosure_header(
        "analysis-other-products",
        &icons::APPS,
        "Other products".to_owned(),
        expanded,
        |state: &mut State| {
            state.analysis.other_products_expanded = !state.analysis.other_products_expanded;
        },
        kit,
    ));
    if expanded {
        disclosure = disclosure
            .child(product_list("analysis-other-product-list").children(
                other.map(|product| product_row(Some(state), product, preferences, kit)),
            ));
    }
    sections.child(panel(disclosure, preferences))
}

fn profile_progress(
    profile: &DatasetProfile,
    error: Option<&str>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let id = profile.job_id.clone();
    let count = format!(
        "{} profiled",
        count_with_total(profile.rows_profiled, profile.total_rows, "row")
    );
    let mut report = rune::col()
        .key("analysis-workspace-progress")
        .gap(7.0)
        .w_full()
        .child(
            rune::row()
                .gap(7.0)
                .center_y()
                .flex_wrap()
                .child(
                    heading(
                        match profile.status {
                            RunStatus::Queued => "Profile queued",
                            RunStatus::Running => "Profiling stored data",
                            RunStatus::Completed => "Profile complete",
                            RunStatus::Failed => "Profile failed",
                            _ => "Profile stopped",
                        },
                        kit,
                    )
                    .wrap(),
                )
                .child(
                    quiet(count, kit)
                        .key("analysis-profile-count")
                        .role("status")
                        .wrap(),
                )
                .child(
                    ActionButton::new("View job")
                        .key("analysis-profile-job")
                        .icon(&icons::JOBS)
                        .on_press(move |state: &mut State| state.open_job(&id))
                        .build(kit, preferences, None),
                ),
        );
    if profile.status == RunStatus::Running {
        if let Some(total) = profile.total_rows.filter(|total| *total > 0) {
            let filled = (profile.rows_profiled.min(total) as f32) / (total as f32);
            let mut bar = rune::row().w_full().h(4.0).radius(3.0).fill(kit.c.layer_02);
            if filled > 0.0 {
                bar = bar.child(
                    rune::row()
                        .grow(filled)
                        .h(4.0)
                        .radius(3.0)
                        .fill(StatusTone::Accent.fg()),
                );
            }
            if filled < 1.0 {
                bar = bar.child(rune::row().grow(1.0 - filled));
            }
            report = report.child(bar.a11y_hidden());
        }
    }
    if let Some(reason) = &profile.failure_reason {
        report = report.child(line(reason, kit).wrap().role("alert"));
    }
    if let Some(error) = error {
        report = report.child(status_retry(
            "analysis-progress-refresh-error",
            error,
            "Retry status",
            State::refresh_dataset_profile,
            preferences,
            kit,
        ));
    }
    panel(report, preferences)
}

fn profile_columns(
    state: &State,
    profile: &DatasetProfile,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut columns = rune::col().gap(6.0).w_full().child(disclosure_header(
        "analysis-profile-columns",
        &icons::MODELS,
        format!("Columns · {}", profile.columns.len()),
        state.analysis.fields_open,
        |state: &mut State| state.analysis.fields_open = !state.analysis.fields_open,
        kit,
    ));
    if state.analysis.fields_open {
        for column in &profile.columns {
            columns = columns.child(glyph_label(
                &icons::MODELS,
                line(
                    format!(
                        "{} · {} missing · {} numeric · {} dated · ≥{} distinct",
                        column.name,
                        column.missing,
                        column.numeric,
                        column.temporal,
                        column.distinct_at_least,
                    ),
                    kit,
                )
                .wrap(),
                kit,
            ));
        }
    }
    panel(columns, preferences)
}

fn profile_page(state: &State, _cx: &Cx<State>, preferences: ViewPreferences, kit: &Kit) -> El {
    let actors = matches!(&state.analysis.profile, Load::Ready(dataset) if dataset.key == DatasetKey::Actors);
    let refreshing = state.analysis.profile_pending();
    let mut body = rune::col()
        .key("analysis-profile")
        .w_full()
        .gap(8.0)
        .child(
            data_header(state, "Dataset Studio", &icons::DATA, preferences, kit).children(
                (actors && !state.analysis_pinned_dataset()).then(|| {
                    ActionButton::new("Refresh dataset")
                        .key("analysis-refresh-actors")
                        .icon(&icons::REFRESH)
                        .finish(MetalFinish::Gunmetal)
                        .busy(refreshing)
                        .disabled(refreshing)
                        .on_press(State::refresh_actor_dataset)
                        .build(kit, preferences, None)
                }),
            ),
        )
        .children(state.analysis.profile_refresh_error.as_ref().map(|error| {
            line(format!("Could not refresh the dataset. {error}"), kit)
                .role("alert")
                .wrap()
        }))
        .children(
            actors
                .then(|| crate::views::actor_seed_notice(state, preferences, kit))
                .flatten(),
        );
    let dataset = match &state.analysis.profile {
        Load::Ready(dataset) => dataset,
        Load::Failed(error) => {
            return body.child(status_retry(
                "analysis-profile-error",
                error,
                "Retry dataset",
                State::retry_analysis_profile,
                preferences,
                kit,
            ));
        }
        _ => {
            return body.child(
                quiet("Opening dataset…", kit)
                    .key("analysis-profile-loading")
                    .role("status"),
            );
        }
    };
    body = body.child(
        rune::row()
            .min_w(0.0)
            .gap(9.0)
            .center_y()
            .child(avatar(source_kind(&dataset.key).0, kit))
            .child(
                rune::col()
                    .min_w(0.0)
                    .grow(1.0)
                    .gap(2.0)
                    .child(
                        heading(dataset.title.clone(), kit)
                            .key("analysis-profile-title")
                            .role("heading")
                            .wrap(),
                    )
                    .child(quiet(profile_summary(dataset), kit).wrap())
                    .child(
                        quiet(format!("Revision {}", dataset.revision), kit)
                            .key("analysis-profile-revision")
                            .wrap(),
                    ),
            ),
    );

    let mut manual = rune::col()
        .gap(6.0)
        .min_w(0.0)
        .w_full()
        .child(disclosure_header(
            "analysis-profile-analyze",
            &icons::APPS,
            "Choose analysis".to_owned(),
            state.analysis.show_all_products,
            |state: &mut State| {
                state.analysis.show_all_products = !state.analysis.show_all_products
            },
            kit,
        ));
    if state.analysis.show_all_products {
        let list = Lens::ALL.into_iter().fold(
            rune::col().gap(5.0).min_w(0.0).w_full().role("list"),
            |list, lens| list.child(lens_row(state, lens, "analysis-choose", preferences, kit)),
        );
        manual = manual.child(list);
    }
    let manual = panel(manual, preferences);
    match &state.analysis.workspace {
        Load::Ready(profile) => {
            body = body.child(profile_progress(
                profile,
                state.analysis.workspace_error.as_deref(),
                preferences,
                kit,
            ));
            if profile.status == RunStatus::Completed {
                body = body.child(guide::view(state, profile, preferences, kit));
            }
            body = body.child(profile_columns(state, profile, preferences, kit));
            if state.analysis_exploration_available() {
                body = body.child(exploration::entry(preferences, kit));
            }
            body.child(studio_products(state, &profile.products, preferences, kit))
                .child(manual)
        }
        Load::Failed(error) => body
            .child(status_retry(
                "analysis-workspace-error",
                error,
                "Retry profile",
                if actors && !state.analysis_pinned_dataset() {
                    State::refresh_actor_dataset
                } else {
                    State::refresh_dataset_profile
                },
                preferences,
                kit,
            ))
            .child(manual),
        Load::Idle if state.analysis_pinned_dataset() => body
            .child(
                ActionButton::new("Load profile for this revision")
                    .key("analysis-load-pinned-profile")
                    .on_press(State::refresh_dataset_profile)
                    .build(kit, preferences, None),
            )
            .child(manual),
        _ => body
            .child(quiet("Opening stored profile…", kit).role("status"))
            .child(manual),
    }
}

fn opening_job(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let body = rune::col().w_full().gap(8.0).child(data_header(
        state,
        "Analysis job",
        &icons::JOBS,
        preferences,
        kit,
    ));
    if let Some(error) = &state.analysis.error {
        body.child(line(error, kit).role("alert").wrap())
    } else {
        body.child(quiet("Opening analysis job…", kit).role("status"))
    }
}

pub(crate) fn published_dialog(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) {
    if state.analysis_pinned_product_visible() {
        return;
    }
    let Some((width, body, pickers)) = product_layout(state, cx, preferences, kit, false) else {
        return;
    };
    let Some(modal) = &state.analysis.product_modal else {
        return;
    };
    layers.extend(ui_components::dialog_layers(
        "analysis-product",
        &modal.title,
        width,
        body,
        true,
        State::dismiss_analysis_output,
        preferences,
        kit,
        ui_components::DialogStyle::Lesson,
    ));
    layers.extend(pickers);
}

pub(crate) fn pinned_product_workspace(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> Option<El> {
    if !state.analysis_pinned_product_visible() {
        return None;
    }
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let (_, body, pickers) = product_layout(state, cx, preferences, kit, true)?;
    layers.extend(pickers);
    let back = if state.studio_workspace.has_selected_case() {
        "Back to investigation"
    } else {
        "Back to Studio"
    };
    Some(
        rune::col()
            .key("studio-pinned-result")
            .min_w(0.0)
            .min_h(0.0)
            .w_full()
            .gap(8.0)
            .px(12.0)
            .child(
                rune::row()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(
                        ActionButton::new(back)
                            .key("studio-pinned-result-back")
                            .icon(&icons::CHEVRON_LEFT)
                            .on_press(State::close_analysis_output)
                            .build(kit, preferences, None),
                    )
                    .child(
                        heading("Analysis result", kit)
                            .key("studio-pinned-result-title")
                            .focusable(true)
                            .focus_ring(2.0, 2.0, kit.c.border_focus)
                            .role("heading"),
                    ),
            )
            .child(body),
    )
}

fn product_layout(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    inline: bool,
) -> Option<(f32, El, Vec<El>)> {
    let modal = state.analysis.product_modal.as_ref()?;
    if !state.analysis_supported() || !state.analysis_product_visible() {
        return None;
    }
    let [shell_width, shell_height] = cx.layout_size("app-shell").unwrap_or([656.0, 480.0]);
    let [workspace_width, workspace_height] = cx
        .layout_size("page-content")
        .unwrap_or([shell_width, shell_height - 55.0]);
    let view = if state.analysis_product_assistant() {
        ProductView::Assistant
    } else if modal.view == ProductView::Assistant {
        ProductView::Overview
    } else {
        modal.view
    };
    let has_inspector = view != ProductView::Overview;
    let wide = if inline {
        use crate::workspace_navigation::WorkspacePanes;
        matches!(
            WorkspacePanes::measure(shell_width, workspace_width, has_inspector),
            WorkspacePanes::All | WorkspacePanes::ResultAndInspector
        )
    } else {
        shell_width >= 1050.0
    };
    let width = if inline {
        (workspace_width - 24.0).max(240.0)
    } else {
        (shell_width - 36.0).clamp(240.0, if wide && has_inspector { 1150.0 } else { 760.0 })
    };
    let body_height = if inline {
        (workspace_height - 52.0).max(180.0)
    } else {
        (shell_height - 112.0).clamp(156.0, 660.0)
    };
    let inspector_width = match view {
        ProductView::Assistant | ProductView::Evidence => 320.0,
        ProductView::Overview => 0.0,
    };
    let product_width = if wide && has_inspector {
        width - inspector_width - 12.0
    } else {
        width
    };
    let mut content = rune::col()
        .key("analysis-product-modal-body")
        .gap(7.0)
        .w_full()
        .min_w(0.0);
    let mut controls = None;
    let mut inspector = None;
    let mut pickers = Vec::new();
    match &modal.run {
        Load::Ready(run) => {
            let finding = product_overview_index(run, modal.finding);
            if view != ProductView::Assistant || wide {
                controls = Some(product_views(state, run, finding, view, preferences, kit));
            }
            if analysis::published(run) {
                content = content.child(
                    rune::row()
                        .gap(8.0)
                        .center_y()
                        .flex_wrap()
                        .child(ui_components::status_pill(
                            "Published",
                            Some(&icons::CHECK),
                            StatusTone::Ok,
                            kit,
                        ))
                        .children(published_coverage(run, kit)),
                );
            } else {
                content = content.child(run_status(run.status, kit));
            }
            let revision = format!("Revision {} · Run {}", run.scope.revision, run.job_id);
            content = content.child(
                quiet(
                    state
                        .analysis_source_title(run)
                        .map_or_else(|| revision.clone(), |title| format!("{title} · {revision}")),
                    kit,
                )
                .key("analysis-product-modal-revision")
                .wrap_anywhere(),
            );
            if let Some(current) = state.current_analysis_revision(run) {
                let dataset = current.key.clone();
                content = content.child(
                    rune::row()
                        .gap(6.0)
                        .center_y()
                        .flex_wrap()
                        .child(
                            quiet(format!("Current revision {}", current.revision), kit)
                                .wrap_anywhere(),
                        )
                        .child(
                            ActionButton::new("Open current revision")
                                .key("analysis-product-current-revision")
                                .on_press_tx(move |state: &mut State, tx| {
                                    state.open_current_analysis_revision(dataset.clone(), tx);
                                })
                                .build(kit, preferences, None),
                        ),
                );
            }
            if run.findings.is_empty() {
                content = content.child(quiet("No saved findings for this run.", kit));
            } else if view == ProductView::Overview || wide {
                content = content.child(product_overview(
                    state,
                    run,
                    product_width,
                    preferences,
                    kit,
                    &mut pickers,
                ));
            }
            if has_inspector {
                let mut evidence = rune::col()
                    .key("analysis-product-inspector")
                    .w_full()
                    .min_w(0.0)
                    .gap(7.0)
                    .child(heading("Evidence", kit).role("heading"));
                if let Some(index) = modal.finding.or(finding) {
                    evidence = evidence.child(finding_row(
                        state,
                        run,
                        index,
                        &run.findings[index],
                        true,
                        preferences,
                        kit,
                    ));
                }
                let assistant = (view == ProductView::Assistant).then(|| {
                    crate::inbox_qa::assistant_tab_panel(state, cx, kit, preferences, false)
                });
                let source = quiet(
                    format!("Revision {} · Run {}", run.scope.revision, run.job_id),
                    kit,
                )
                .wrap_anywhere();
                let tab = if view == ProductView::Assistant {
                    crate::evidence_inspector::Tab::Assistant
                } else {
                    crate::evidence_inspector::Tab::Evidence
                };
                inspector = Some(crate::evidence_inspector::view_with_keys(
                    "Back to result",
                    source,
                    evidence,
                    assistant,
                    tab,
                    |state, tx| state.select_analysis_product_view(ProductView::Overview, tx),
                    |state, tx| state.select_analysis_product_view(ProductView::Evidence, tx),
                    (
                        "analysis-product-assistant-return",
                        "analysis-product-assistant-evidence",
                    ),
                    preferences,
                    kit,
                ));
            }
        }
        Load::Failed(error) => {
            content = content.child(status_retry(
                "analysis-product-modal-error",
                error,
                "Retry",
                State::refresh_analysis_output,
                preferences,
                kit,
            ));
        }
        _ => content = content.child(quiet("Loading saved findings…", kit).role("status")),
    }
    let scroll_height = body_height - if controls.is_some() { 46.0 } else { 0.0 };
    let scroll =
        crate::views::scroll_contents(content, "analysis-product-modal-scroll").h(scroll_height);
    let body = match inspector {
        Some(inspector) if wide => rune::row()
            .w_full()
            .h(scroll_height)
            .min_w(0.0)
            .gap(12.0)
            .child(scroll.grow(1.0).min_w(0.0))
            .child(inspector.w(inspector_width).h_full().min_h(0.0)),
        Some(inspector) => inspector.h(body_height),
        None => scroll,
    };
    Some((
        width,
        rune::col()
            .w_full()
            .min_w(0.0)
            .children(controls)
            .child(body),
        pickers,
    ))
}

fn product_views(
    state: &State,
    run: &AnalysisRun,
    finding: Option<usize>,
    view: ProductView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let tabs = [
        (
            ProductView::Overview,
            "Overview",
            "analysis-product-overview",
        ),
        (
            ProductView::Evidence,
            "Evidence",
            "analysis-product-evidence",
        ),
    ]
    .into_iter()
    .fold(
        rune::row()
            .role("radiogroup")
            .label("Product view")
            .focus_group()
            .gap(4.0)
            .px(16.0)
            .py(5.0),
        |tabs, (option, label, key)| {
            let selected = view == option;
            tabs.child(
                ActionButton::new(label)
                    .key(key)
                    .finish(if selected {
                        MetalFinish::Gunmetal
                    } else {
                        MetalFinish::ObsidianPill
                    })
                    .on_press_tx(move |state: &mut State, tx| {
                        state.select_analysis_product_view(option, tx)
                    })
                    .build(kit, preferences, None)
                    .role("radio")
                    .focus_selected(selected),
            )
        },
    );
    rune::row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .child(tabs)
        .children(
            (view != ProductView::Assistant && state.analysis_assistant_source(run).is_some())
                .then(|| {
                    ActionButton::new("Ask Assistant")
                        .key(analysis::ASK_PRODUCT)
                        .icon(&icons::ASSISTANT_EXPLAIN)
                        .on_press_tx(move |state: &mut State, tx| {
                            state.open_review_assistant(finding, tx);
                        })
                        .build(kit, preferences, None)
                }),
        )
}

fn product_overview_options(run: &AnalysisRun) -> Vec<usize> {
    let mut options: Vec<usize> = run.findings.iter().enumerate().filter_map(|(index, finding)| {
        let graphical = finding.chart.as_ref().is_some_and(|chart| !chart.marks.is_empty())
            || matches!(&finding.data, Some(FindingData::Graph { edges, .. }) if !edges.is_empty());
        let review_table = matches!(run.lens, Lens::EntityLinkReview | Lens::Spectrum)
            && finding.stage == Stage::Analyze
            && matches!(&finding.data, Some(FindingData::Table { .. }));
        let supported = !matches!(finding.verification, Verification::Unsupported | Verification::Rejected);
        (supported && (graphical || review_table)).then_some(index)
    }).collect();
    options.sort_by_key(|&index| {
        let finding = &run.findings[index];
        let relationship = matches!(&finding.data, Some(FindingData::Graph { .. }));
        let prefers_graph = matches!(run.lens, Lens::Nexus | Lens::EntityLinkReview);
        let priority_stage = if run.lens == Lens::Sentinel {
            Stage::Vet
        } else {
            Stage::Analyze
        };
        (
            relationship != prefers_graph,
            finding.stage != priority_stage,
            finding.lens.is_some_and(|lens| lens != run.lens),
            spectrum_projection(run.lens, finding),
        )
    });
    let mut titles = BTreeSet::new();
    options.retain(|&index| titles.insert(run.findings[index].title.as_str()));

    options
}

pub(super) fn product_overview_index(run: &AnalysisRun, selected: Option<usize>) -> Option<usize> {
    selected
        .filter(|&index| index < run.findings.len())
        .or_else(|| product_overview_options(run).first().copied())
        .or_else(|| {
            (0..run.findings.len()).find(|&index| {
                let finding = &run.findings[index];
                finding.stage == Stage::Analyze
                    && !matches!(
                        finding.verification,
                        Verification::Unsupported | Verification::Rejected
                    )
            })
        })
}

fn product_overview(
    state: &State,
    run: &AnalysisRun,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    let Some(modal) = state.analysis.product_modal.as_ref() else {
        return rune::col();
    };
    let options = product_overview_options(run);

    let (index, finding) = if let Some(index) = modal
        .finding
        .filter(|index| options.contains(index))
        .or_else(|| options.first().copied())
    {
        (index, &run.findings[index])
    } else {
        let legacy = run
            .findings
            .iter()
            .enumerate()
            .find(|(_, finding)| {
                finding.stage == Stage::Analyze
                    && finding.data.is_some()
                    && !matches!(
                        finding.verification,
                        Verification::Unsupported | Verification::Rejected
                    )
            })
            .or_else(|| {
                run.findings.iter().enumerate().find(|(_, finding)| {
                    finding.data.is_some()
                        && !matches!(
                            finding.verification,
                            Verification::Unsupported | Verification::Rejected
                        )
                })
            });
        let mut summary = rune::col().gap(8.0).w_full().min_w(0.0);
        if let Some((index, finding)) = legacy {
            summary = summary
                .child(brief::opening(finding, run.lens, kit))
                .child(quiet(finding.verification.label(), kit))
                .children(finding_coverage(run.lens, finding).map(|text| quiet(text, kit).wrap()))
                .children(brief::reading(finding, true, kit));
            if let Some(FindingData::Table { columns, rows }) = &finding.data {
                summary = summary.child(value_table(columns, rows, width < 640.0, None, kit));
            }
            summary = summary
                .child(brief::closing(finding, run.lens, None, kit))
                .child(
                    ActionButton::new("View evidence")
                        .key("analysis-brief-evidence")
                        .on_press_tx(move |state: &mut State, tx| {
                            state.select_analysis_product_evidence(index, tx)
                        })
                        .build(kit, preferences, None),
                );
        } else {
            summary =
                summary.child(quiet("Open Evidence to review the saved findings.", kit).wrap());
        }
        if state.analysis.data == Some(DataPage::Profile)
            && analysis::published(run)
            && state.analysis_can_run()
        {
            summary = summary.child(
                ActionButton::new("Open analysis setup")
                    .key("analysis-rebuild-product")
                    .icon(&icons::ROUTE)
                    .on_press_tx(State::reopen_analysis_product_setup)
                    .build(kit, preferences, None),
            );
        }
        return summary;
    };

    let mut summary = rune::col()
        .key("analysis-product-visual")
        .gap(8.0)
        .w_full()
        .min_w(0.0);
    let navigation = brief::navigation(&options, index, preferences, kit);
    if options.len() > 1 {
        let labels: Vec<String> = options
            .iter()
            .map(|&index| run.findings[index].title.clone())
            .collect();
        let current = options
            .iter()
            .position(|&option| option == index)
            .map(|position| labels[position].clone());
        summary = summary.child(picker(
            state,
            ("analysis-product-finding", "Finding", &icons::OBSERVE),
            &labels,
            current.as_deref(),
            {
                let labels = labels.clone();
                move |state, label| {
                    if let Some(position) = labels.iter().position(|option| option == label) {
                        state.select_analysis_product_finding(options[position]);
                    }
                }
            },
            kit,
            layers,
        ));
    }
    let (glyph, tone) = verification_signal(finding.verification);
    summary = summary.child(brief::opening(finding, run.lens, kit));
    summary = summary.child(
        rune::row()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(ui_components::status_pill(
                finding.verification.label(),
                Some(glyph),
                tone,
                kit,
            ))
            .children(
                finding_coverage(run.lens, finding).map(|coverage| quiet(coverage, kit).wrap()),
            ),
    );
    let counts = finding
        .chart
        .as_ref()
        .filter(|_| modal.compare_finding == Some(index))
        .and_then(comparison::count_chart);
    if counts.is_none() {
        summary = summary.children(brief::reading(finding, modal.table, kit));
    }

    let supplement = run
        .findings
        .iter()
        .enumerate()
        .find_map(|(other, candidate)| {
            if other == index {
                return None;
            }
            if text_clue(run.lens, candidate) {
                Some((
                    other,
                    "Review text clues",
                    "analysis-product-text-clues",
                    &icons::CONNECT,
                ))
            } else if spectrum_projection(run.lens, candidate) {
                Some((
                    other,
                    "View numeric projection",
                    "analysis-product-projection",
                    &icons::MODELS,
                ))
            } else {
                None
            }
        });
    let mut actions = rune::row().gap(6.0).flex_wrap();
    if let Some((other, label, key, icon)) = supplement {
        actions = actions.child(
            ActionButton::new(label)
                .key(key)
                .icon(icon)
                .on_press_tx(move |state: &mut State, tx| {
                    state.select_analysis_product_finding(other);
                    tx.focus("analysis-product-citations".to_owned(), tx.focus_visible());
                })
                .build(kit, preferences, None),
        );
    }
    if !finding.evidence.is_empty() && state.current_analysis_revision(run).is_some() {
        actions = actions.child(
            quiet(
                "The dataset changed. Open Evidence for the saved references.",
                kit,
            )
            .wrap(),
        );
    } else if !finding.evidence.is_empty() {
        actions = actions.child(
            ActionButton::new("Review source rows")
                .key("analysis-product-citations")
                .icon(&icons::SOURCES)
                .on_press_tx(move |state: &mut State, tx| {
                    state.select_analysis_product_evidence(index, tx);
                })
                .build(kit, preferences, None),
        );
    }
    let mark = modal.mark.filter(|_| modal.finding == Some(index));
    let chart_width = width - 48.0;
    if let Some(chart) = &finding.chart {
        let mut chart_controls = [(false, "Chart"), (true, "Table")].into_iter().fold(
            rune::row()
                .gap(6.0)
                .flex_wrap()
                .role("group")
                .label("Finding presentation"),
            |row, (table, label)| {
                row.child(
                    ActionButton::new(label)
                        .key(format!("analysis-product-{}", label.to_ascii_lowercase()))
                        .finish(if modal.table == table {
                            MetalFinish::Gunmetal
                        } else {
                            MetalFinish::ObsidianPill
                        })
                        .on_press(move |state: &mut State| {
                            if let Some(modal) = &mut state.analysis.product_modal {
                                modal.table = table;
                            }
                        })
                        .build(kit, preferences, None)
                        .checked(modal.table == table),
                )
            },
        );
        if let Some(kind) = comparison::comparison(chart) {
            let showing = counts.is_some();
            let (label, cue) = kind.guidance(showing);
            chart_controls = chart_controls.child(
                ActionButton::new(label)
                    .key("analysis-product-compare")
                    .on_press(move |state: &mut State| {
                        if let Some(modal) = &mut state.analysis.product_modal {
                            modal.compare_finding = (!showing).then_some(index);
                        }
                    })
                    .build(kit, preferences, None)
                    .checked(showing),
            );
            if showing {
                summary = summary.child(
                    quiet(cue, kit)
                        .key("analysis-brief-reading")
                        .role("status")
                        .wrap_anywhere(),
                );
            }
        }
        let chart = counts.as_ref().unwrap_or(chart);
        summary =
            summary
                .child(chart_controls)
                .children(chart.comparison_labels.as_ref().map(|[earlier, later]| {
                    quiet(format!("{earlier} to {later}"), kit).wrap_anywhere()
                }));
        let rendered = (!modal.table)
            .then(|| visuals::chart(chart, index, chart_width, mark, true, kit))
            .flatten();
        if let Some(rendered) = rendered {
            summary = summary.child(rendered);
        } else {
            let table = chart.marks.iter().enumerate().fold(
                rune::col().w_full().min_w(0.0).gap(4.0),
                |table, (position, value)| {
                    table.child(visuals::evidence_table_button(
                        format!("analysis-product-table-mark-{position}"),
                        visuals::mark_description(value, chart),
                        mark == Some(position),
                        move |state, tx| state.select_analysis_product_mark(index, position, tx),
                        kit,
                    ))
                },
            );
            summary = summary.child(table);
            if let Some(FindingData::Table { columns, rows }) = &finding.data {
                let row = mark.and_then(|mark| chart.marks.get(mark)?.table_row);
                summary = summary.child(value_table(columns, rows, width < 640.0, row, kit));
            }
        }
    } else if let Some(FindingData::Graph { nodes, edges }) = &finding.data {
        summary = summary.child(
            visuals::relationship_graph(nodes, edges, index, chart_width, mark, true, kit)
                .unwrap_or_else(|| graph(nodes, edges, None, kit)),
        );
    } else if let Some(FindingData::Table { columns, rows }) = &finding.data {
        summary = summary.child(value_table(columns, rows, width < 640.0, None, kit));
    }
    summary = summary.child(brief::closing(finding, run.lens, mark, kit));
    if supplement.is_some() || !finding.evidence.is_empty() {
        summary = summary.child(actions);
    }
    summary = summary.child(crate::studio_workspace::review_action(
        state,
        run,
        finding,
        preferences,
        kit,
    ));
    summary.children(navigation)
}

fn text_clue(lens: Lens, finding: &Finding) -> bool {
    lens == Lens::EntityLinkReview
        && finding.stage == Stage::Publish
        && finding.verification == Verification::Inferred
}

fn spectrum_projection(lens: Lens, finding: &Finding) -> bool {
    lens == Lens::Spectrum
        && finding.stage == Stage::Analyze
        && finding.verification == Verification::Estimated
        && matches!(&finding.data, Some(FindingData::Table { .. }))
}

fn finding_coverage(lens: Lens, finding: &Finding) -> Option<String> {
    let contribution = finding.denominator.map(|rows| {
        if spectrum_projection(finding.lens.unwrap_or(lens), finding) {
            format!("{} in the projection", count_label(rows, "complete row"))
        } else {
            format!(
                "{} contributing to this finding",
                count_label(rows, "observation")
            )
        }
    });
    let Some(input) = finding.coverage else {
        return contribution;
    };
    let total = input
        .total_rows
        .map_or_else(|| "unknown".to_owned(), |count| count.to_string());
    let mut detail = format!(
        "{} · {} rows examined · {total} total",
        input.method.label(),
        input.rows_examined,
    );
    if let Some(count) = contribution {
        detail.push_str(" · ");
        detail.push_str(&count);
    }
    Some(detail)
}

fn comparison_totals(
    index: usize,
    finding: &Finding,
    mark: Option<&ChartMark>,
    kit: &Kit,
) -> Option<El> {
    let Some(FindingData::Table { columns, rows }) = &finding.data else {
        return None;
    };
    let (base, extra) = columns.split_at_checked(CHANGE_COMPARISON_COLUMNS.len())?;
    if base != CHANGE_COMPARISON_COLUMNS {
        return None;
    }
    if extra.is_empty() {
        return Some(quiet("This saved comparison has no stored totals.", kit).wrap());
    }
    if extra != CHANGE_COMPARISON_TOTALS {
        return None;
    }
    let chart = finding.chart.as_ref()?;
    let labels = chart.comparison_labels.as_ref()?;
    let table_row = match mark {
        Some(mark) => mark.table_row?,
        None => 0,
    };
    let row = rows.get(table_row)?;
    let total_position = CHANGE_COMPARISON_COLUMNS.len();
    let eligible = [row.get(3)?.parse().ok()?, row.get(4)?.parse().ok()?];
    let totals = [row.get(total_position)?, row.get(total_position + 1)?];
    let mut summary = rune::col()
        .key(format!("analysis-finding-{index}-period-totals"))
        .gap(4.0)
        .w_full()
        .min_w(0.0);
    for (period, (total, count)) in labels.iter().zip(totals.into_iter().zip(eligible)) {
        let total = if total == "—" {
            "Total unavailable".to_owned()
        } else {
            format!(
                "{} {} total",
                total.strip_suffix(".0").unwrap_or(total),
                chart.unit
            )
        };
        summary = summary.child(
            quiet(
                format!(
                    "{period} · {total} · {}",
                    count_label(count, "eligible row")
                ),
                kit,
            )
            .wrap_anywhere(),
        );
    }
    Some(summary)
}

fn ask_product(
    state: &State,
    run: &AnalysisRun,
    title: &str,
    finding: Option<&Finding>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let source = state.analysis_assistant_source(run)?;
    let title = state
        .analysis_source_title(run)
        .unwrap_or_else(|| title.to_owned());
    let finding = finding.and_then(|finding| Some((finding.id.clone()?, finding.title.clone())));
    Some(
        ActionButton::new("Ask Assistant")
            .key(analysis::ASK_PRODUCT)
            .icon(&icons::ASSISTANT_EXPLAIN)
            .on_press_tx(move |state: &mut State, tx| {
                state.explain_analysis_selection(
                    &source,
                    &title,
                    finding
                        .as_ref()
                        .map(|(id, title)| (id.as_str(), title.as_str())),
                    tx,
                );
            })
            .build(kit, preferences, None),
    )
}

fn published_coverage(run: &AnalysisRun, kit: &Kit) -> Option<El> {
    let receipt = run
        .receipts
        .iter()
        .find(|receipt| receipt.stage == Stage::Verify && receipt.status == StageStatus::Complete)
        .or_else(|| {
            run.receipts.iter().find(|receipt| {
                receipt.stage == Stage::Publish && receipt.status == StageStatus::Complete
            })
        })?;
    let (read, total, method) = match &receipt.coverage {
        Some(coverage) => (
            coverage.rows_examined,
            coverage.total_rows,
            Some(coverage.method.label()),
        ),
        None => (receipt.rows_read, receipt.rows_total, None),
    };
    let mut coverage = format!(
        "Verification · {} examined",
        count_with_total(read, total, "row")
    );
    if let Some(method) = method {
        coverage.push_str(" · ");
        coverage.push_str(method);
    } else if total.is_some() {
        coverage.push_str(" · Coverage method unavailable");
    }
    if total.is_none() {
        coverage.push_str(" · Total unknown");
    }
    Some(quiet(coverage, kit).key("analysis-product-coverage").wrap())
}

fn plan_preview(lens: Lens, preferences: ViewPreferences, kit: &Kit) -> El {
    panel(
        rune::col()
            .key("analysis-product-plan")
            .gap(4.0)
            .child(glyph_label(
                &icons::ROUTE,
                heading("Analysis plan", kit),
                kit,
            ))
            .child(
                quiet(
                    format!("Profile → {} → Verify → Publish", lens.label()),
                    kit,
                )
                .wrap(),
            ),
        preferences,
    )
}

fn product_header(
    title: &str,
    icon: &'static Icon,
    purpose: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    rune::row()
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .child(back_button(
            "Back to products",
            "analysis-app-back",
            State::close_analysis_product,
            preferences,
            kit,
        ))
        .child(
            rune::row()
                .gap(8.0)
                .center_y()
                .min_w(0.0)
                .child(avatar(icon, kit).key("analysis-app-avatar"))
                .child(
                    rune::col()
                        .gap(2.0)
                        .min_w(0.0)
                        .child(heading(title, kit).role("heading").wrap())
                        .child(quiet(purpose, kit).wrap()),
                ),
        )
}

fn picker(
    state: &State,
    identity: (&str, &str, &'static Icon),
    options: &[String],
    current: Option<&str>,
    choose: impl Fn(&mut State, &str) + Clone + 'static,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    let (id, label, icon) = identity;
    let toggle = id.to_owned();
    let select = Select::new(id, options)
        .label(label)
        .placeholder(label)
        .width(242.0)
        .current(current)
        .open(state.analysis.picker.as_deref() == Some(id))
        .disabled(options.is_empty() || state.analysis.submitting)
        .on_toggle(move |state: &mut State| {
            state.analysis.picker = if state.analysis.picker.as_ref() == Some(&toggle) {
                None
            } else {
                Some(toggle.clone())
            };
        })
        .on_close(|state: &mut State| state.analysis.picker = None)
        .on_choose(move |state: &mut State, value, _| choose(state, value))
        .build(kit, layers)
        .help(label);
    glyph_label(icon, select, kit)
}

fn field_picker(
    state: &State,
    lens: Lens,
    profile: &DatasetRef,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> Option<El> {
    let field = match lens {
        Lens::Ensemble => (FieldRole::Group, "Group field", &icons::ROLES),
        Lens::Nexus => (FieldRole::Group, "Relationship field", &icons::BRAIN),
        Lens::Pulse => (FieldRole::Order, "Ordered field", &icons::STOPWATCH),
        Lens::ChangeInvestigation => (FieldRole::Order, "Date field", &icons::STOPWATCH),
        Lens::Oracle | Lens::ModelReadiness => (FieldRole::Target, "Target field", &icons::OBSERVE),
        _ => return None,
    };
    scope_field_picker(state, field, profile, kit, layers)
}

fn scope_field_picker(
    state: &State,
    field: (FieldRole, &str, &'static Icon),
    profile: &DatasetRef,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> Option<El> {
    let (role, label, icon) = field;
    let scope = state.analysis.scope.as_ref()?;
    let (key, selected) = match role {
        FieldRole::Group => ("analysis-group-field", &scope.group_field),
        FieldRole::Order => ("analysis-order-field", &scope.order_field),
        FieldRole::Target => ("analysis-target-field", &scope.target_field),
    };
    // The clear choice is kept distinct even if the source has an identically named column.
    let mut clear = "No field selected".to_owned();
    while profile.fields.contains(&clear) {
        clear.push(' ');
    }
    let mut options = vec![clear.clone()];
    options.extend(profile.fields.iter().cloned());
    Some(picker(
        state,
        (key, label, icon),
        &options,
        selected.as_deref(),
        move |state, value| {
            state.set_analysis_role(role, (value != clear).then(|| value.to_owned()));
        },
        kit,
        layers,
    ))
}

fn fields_picker(state: &State, profile: &DatasetRef, kit: &Kit) -> El {
    let scope = state.analysis.scope.as_ref();
    let chosen = scope.map_or(0, |scope| scope.fields.len());
    let count = if chosen == 0 {
        profile.fields.len()
    } else {
        chosen
    };
    let mut controls = rune::col()
        .min_w(0.0)
        .w_full()
        .gap(4.0)
        .child(disclosure_header(
            "analysis-fields",
            &icons::MODELS,
            format!("Fields · {count}"),
            state.analysis.fields_open,
            |state: &mut State| state.analysis.fields_open = !state.analysis.fields_open,
            kit,
        ));
    if state.analysis.fields_open {
        let mut list = rune::col().gap(4.0).w_full().min_w(0.0);
        for (index, field) in profile.fields.iter().enumerate() {
            let field = field.clone();
            let label = field.clone();
            let selected =
                scope.is_some_and(|scope| scope.fields.is_empty() || scope.fields.contains(&field));
            list = list.child(ui_components::inline_toggle_row(
                format!("analysis-field-{index}"),
                selected,
                &label,
                None,
                state.analysis.submitting,
                kit,
                move |state: &mut State| state.toggle_analysis_field(field.clone()),
            ));
        }
        controls = controls.child(
            rune::col()
                .key("analysis-fields-scroll")
                .w_full()
                .max_h(168.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        );
    }
    controls
}

fn stage_tone(status: StageStatus) -> StatusTone {
    match status {
        StageStatus::Running => StatusTone::Accent,
        StageStatus::Complete => StatusTone::Ok,
        StageStatus::Failed => StatusTone::Err,
        StageStatus::Skipped => StatusTone::Warn,
        StageStatus::Cancelled | StageStatus::Pending => StatusTone::Neutral,
        _ => StatusTone::Neutral,
    }
}

fn stage_glyph(stage: Stage) -> &'static Icon {
    match stage {
        Stage::Ingest => &icons::DATA,
        Stage::Extract => &icons::MODELS,
        Stage::Vet => &icons::SHIELD_CHECK,
        Stage::Organize => &icons::CONNECT,
        Stage::Analyze => &icons::OBSERVE,
        Stage::Verify => &icons::CHECK,
        Stage::Publish => &icons::SOURCES,
        _ => &icons::APPS,
    }
}

fn stage_icon(stage: Stage, status: StageStatus) -> &'static Icon {
    match status {
        StageStatus::Running => &icons::BOLT,
        StageStatus::Complete => &icons::CHECK,
        StageStatus::Failed | StageStatus::Skipped => &icons::ALERT,
        StageStatus::Cancelled => &icons::CHEVRON_LEFT,
        _ => stage_glyph(stage),
    }
}

fn stage_ribbon(lens: Lens, run: Option<&AnalysisRun>, kit: &Kit) -> El {
    let active_stage = analysis::lens_stage(lens);
    Stage::ALL.into_iter().fold(
        rune::row()
            .key("analysis-stage-ribbon")
            .role("group")
            .label("Analysis pipeline")
            .gap(5.0)
            .flex_wrap()
            .w_full(),
        |ribbon, stage| {
            let receipt =
                run.and_then(|run| run.receipts.iter().find(|receipt| receipt.stage == stage));
            let status = receipt.map_or(StageStatus::Pending, |receipt| receipt.status);
            let caption = format!("{} · {}", stage.label(), status.label());
            let tone = if receipt.is_none() && stage == active_stage {
                StatusTone::Info
            } else {
                stage_tone(status)
            };
            ribbon.child(
                ui_components::status_pill(
                    stage.label(),
                    Some(stage_icon(stage, status)),
                    tone,
                    kit,
                )
                .key(format!("analysis-stage-{}", stage.id()))
                .label(caption.clone())
                .help(caption),
            )
        },
    )
}

fn run_status(status: RunStatus, kit: &Kit) -> El {
    let (icon, tone) = match status {
        RunStatus::Queued => (&icons::STOPWATCH, StatusTone::Accent),
        RunStatus::Running => (&icons::BOLT, StatusTone::Accent),
        RunStatus::Completed => (&icons::CHECK, StatusTone::Ok),
        RunStatus::Failed => (&icons::ALERT, StatusTone::Err),
        _ => (&icons::CHEVRON_LEFT, StatusTone::Neutral),
    };
    ui_components::status_pill(status.label(), Some(icon), tone, kit)
}

fn run_commands(
    state: &State,
    lens: Lens,
    run: Option<&AnalysisRun>,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    let busy = state.analysis.submitting
        || state.analysis.job_reading
        || state.analysis.run.as_ref().is_some_and(analysis::active);
    let stage = analysis::lens_stage(lens);
    let missing = state
        .analysis
        .scope
        .as_ref()
        .and_then(|scope| analysis::prerequisite(lens, scope));
    let ready = state.analysis_can_run()
        && state.analysis.profile_completed()
        && state.analysis.scope.is_some();
    let mut panel = rune::col().key("analysis-run-actions").w_full().gap(6.0);
    if let Some(reason) = missing {
        panel = panel.child(
            ui_components::status_pill(reason, Some(&icons::ALERT), StatusTone::Warn, kit)
                .key("analysis-prerequisite"),
        );
    }
    if let Some(active) = run.filter(|run| analysis::active(run)) {
        let job = active.job_id.clone();
        return panel.child(
            rune::row()
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(run_status(active.status, kit))
                .child(
                    ActionButton::new("View job")
                        .key("analysis-view-job")
                        .icon(&icons::JOBS)
                        .on_press(move |state: &mut State| state.open_job(&job))
                        .build(kit, preferences, None),
                )
                .child(
                    ActionButton::new("Cancel analysis")
                        .key("analysis-cancel-run")
                        .icon(&icons::CHEVRON_LEFT)
                        .disabled(
                            state.analysis.submitting || !state.analysis_can_cancel(active.status),
                        )
                        .on_press(State::cancel_analysis_run)
                        .build(kit, preferences, None),
                ),
        );
    }
    if !state.analysis.profile_completed() && run.is_none() {
        panel =
            panel.child(quiet("Build becomes available when the profile is complete.", kit).wrap());
    }
    if state.analysis.confirmation {
        let Some(scope) = state.analysis.scope.as_ref() else {
            return panel;
        };
        let fields = if scope.fields.is_empty() {
            "All fields".to_owned()
        } else {
            count_label(scope.fields.len() as u64, "selected field")
        };
        let mut detail = rune::col()
            .key("analysis-full-confirmation")
            .role("group")
            .label("Confirm full analysis")
            .w_full()
            .gap(6.0)
            .child(glyph_label(
                &icons::APPS,
                heading("Run all lenses?", kit),
                kit,
            ));
        let mut source = format!("Revision {} · {fields}", scope.revision);
        if let Load::Ready(profile) = &state.analysis.profile {
            let mut choices = rune::row().w_full().min_w(0.0).gap(6.0).flex_wrap();
            for field in [
                (FieldRole::Group, "Group field", &icons::ROLES),
                (FieldRole::Order, "Ordered field", &icons::STOPWATCH),
                (FieldRole::Target, "Target field", &icons::OBSERVE),
            ] {
                choices = choices.children(scope_field_picker(state, field, profile, kit, layers));
            }
            if let Some(count) = profile.row_count {
                source.push_str(&format!(" · {}", count_label(count, "source record")));
            }
            detail = detail.child(choices);
        }
        detail = detail.child(glyph_label(&icons::DATA, quiet(source, kit).wrap(), kit));
        detail = detail.child(quiet(
            "Spectrum, Sentinel, Ensemble and Pulse scan all records. Resolve, Nexus and Oracle stop at 4,096 rows or 16 MiB, whichever comes first. Skipped stages include a reason.",
            kit,
        ).wrap());
        return panel.child(
            detail.child(
                rune::row()
                    .gap(6.0)
                    .flex_wrap()
                    .child(
                        ActionButton::new("Start analysis")
                            .key("analysis-full-confirm")
                            .icon(&icons::CHECK)
                            .finish(MetalFinish::FracturedConfirm)
                            .disabled(busy || !ready)
                            .on_press(|state: &mut State| state.submit_analysis_run(RunMode::Full))
                            .build(kit, preferences, None),
                    )
                    .child(
                        ActionButton::new("Cancel")
                            .key("analysis-full-cancel")
                            .icon(&icons::CHEVRON_LEFT)
                            .on_press(|state: &mut State| state.analysis.confirmation = false)
                            .build(kit, preferences, None),
                    ),
            ),
        );
    }
    let stage_help = format!(
        "{} · Includes required earlier stages for this revision",
        stage.label()
    );
    let mut actions = rune::row()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(
            ActionButton::new("Build product")
                .key("analysis-run-continue")
                .icon(&icons::ROUTE)
                .finish(MetalFinish::GoldCta)
                .disabled(!ready || busy || missing.is_some())
                .on_press(|state: &mut State| state.submit_analysis_run(RunMode::Continue))
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new("Run stage")
                .key("analysis-run-stage")
                .icon(identity(lens).0)
                .disabled(!ready || busy || missing.is_some())
                .on_press(move |state: &mut State| state.submit_analysis_run(RunMode::Stage(stage)))
                .build(kit, preferences, None)
                .description(stage_help.clone())
                .help(stage_help),
        );
    if !lens.is_combined() {
        actions = actions.child(
            ActionButton::new("Run all lenses")
                .key("analysis-run-full")
                .icon(&icons::APPS)
                .disabled(!ready || busy)
                .on_press(|state: &mut State| state.submit_analysis_run(RunMode::Full))
                .build(kit, preferences, None),
        );
    }
    if let Some(run) = run {
        let id = run.job_id.clone();
        actions = actions.child(
            ActionButton::new("View job")
                .key("analysis-view-job")
                .icon(&icons::JOBS)
                .on_press(move |state: &mut State| state.open_job(&id))
                .build(kit, preferences, None),
        );
        if matches!(run.status, RunStatus::Failed | RunStatus::Cancelled) {
            let mode = run.mode;
            actions = actions.child(
                ActionButton::new("Retry analysis")
                    .key("analysis-retry-run")
                    .icon(&icons::REFRESH)
                    .disabled(!ready || busy)
                    .on_press(move |state: &mut State| state.submit_analysis_run(mode))
                    .build(kit, preferences, None),
            );
        }
    }
    panel.child(actions)
}

fn lens_page(
    state: &State,
    lens: Lens,
    compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    let (icon, purpose, _) = identity(lens);
    let run = state.analysis.current_run(lens);
    let published = run.is_some_and(analysis::published);
    let title = state
        .analysis
        .product(lens)
        .map_or_else(|| lens.label(), |product| product.title.as_str());
    let mut body = rune::col()
        .key(format!("analysis-lens-{}", lens.id()))
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(product_header(title, icon, purpose, preferences, kit))
        .child(stage_ribbon(lens, run, kit));
    if let Some(run) = run.filter(|_| published) {
        body = body.child(
            rune::row()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    ui_components::status_pill(
                        "Published",
                        Some(&icons::CHECK),
                        StatusTone::Ok,
                        kit,
                    )
                    .key("analysis-product-published"),
                )
                .children(published_coverage(run, kit))
                .children(ask_product(state, run, title, None, preferences, kit)),
        );
    } else {
        body = body.child(plan_preview(lens, preferences, kit));
    }
    let mut form = rune::col().gap(8.0).w_full().min_w(0.0);
    match &state.analysis.profile {
        Load::Ready(profile) => {
            form = form
                .child(glyph_label(
                    source_kind(&profile.key).0,
                    quiet(
                        format!(
                            "{} · {} · Revision {}",
                            profile.title,
                            profile_summary(profile),
                            profile.revision
                        ),
                        kit,
                    )
                    .wrap(),
                    kit,
                ))
                .children(
                    (!state.analysis.confirmation)
                        .then(|| field_picker(state, lens, profile, kit, layers))
                        .flatten(),
                )
                .child(fields_picker(state, profile, kit));
            if !state.analysis.confirmation {
                let extra: &[(FieldRole, &str, &Icon)] = match lens {
                    Lens::Pulse | Lens::Ensemble => {
                        &[(FieldRole::Target, "Measure field", &icons::MODELS)]
                    }
                    Lens::ChangeInvestigation => &[
                        (FieldRole::Group, "Group field", &icons::ROLES),
                        (FieldRole::Target, "Measure field", &icons::MODELS),
                    ],
                    Lens::ModelReadiness => &[
                        (FieldRole::Order, "Time or order field", &icons::STOPWATCH),
                        (FieldRole::Group, "Entity or group field", &icons::ROLES),
                    ],
                    _ => &[],
                };
                for &field in extra {
                    form = form.children(scope_field_picker(state, field, profile, kit, layers));
                }
            }
        }
        Load::Loading => {
            form = form.child(glyph_label(
                &icons::STOPWATCH,
                quiet("Loading dataset…", kit).role("status"),
                kit,
            ))
        }
        Load::Failed(error) => {
            form = form.child(status_retry(
                "analysis-profile-error",
                error,
                "Retry profile",
                State::retry_analysis_profile,
                preferences,
                kit,
            ))
        }
        _ => {}
    }
    if let Some(error) = &state.analysis.error {
        form = form.child(glyph_label(
            &icons::ALERT,
            line(error, kit).key("analysis-error").role("alert").wrap(),
            kit,
        ));
    }
    if state.analysis.job_reading && run.is_none() {
        form = form.child(glyph_label(
            &icons::STOPWATCH,
            quiet("Checking previous analysis…", kit).role("status"),
            kit,
        ));
    }
    if state.analysis.scope.is_some() {
        form = form.child(run_commands(state, lens, run, preferences, kit, layers));
    }
    let controls = panel(form, preferences);
    if let Some(run) = run {
        let receipts = run_panel(run, preferences, kit);
        let findings = findings_view(state, run, compact, preferences, kit, layers);
        if published {
            body.child(findings).child(receipts).child(controls)
        } else if analysis::active(run) || run.findings.is_empty() {
            body.child(controls).child(receipts).child(findings)
        } else {
            body.child(controls).child(findings).child(receipts)
        }
    } else {
        body.child(controls)
    }
}

pub(crate) fn run_panel(run: &AnalysisRun, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut body = rune::col()
        .key("analysis-receipts")
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .child(
            rune::row()
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(glyph_label(
                    &icons::ROUTE,
                    heading("Stage receipts", kit).role("heading"),
                    kit,
                ))
                .child(run_status(run.status, kit)),
        );
    for receipt in &run.receipts {
        let rows = if let Some(total) = receipt.rows_total {
            format!("{} / {}", receipt.rows_read, count_label(total, "record"))
        } else if receipt.rows_read > 0 {
            format!("{} read", count_label(receipt.rows_read, "record"))
        } else {
            String::new()
        };
        body = body.child(
            rune::col()
                .key(format!("analysis-receipt-{}", receipt.stage.id()))
                .w_full()
                .gap(3.0)
                .min_w(0.0)
                .child(
                    rune::row()
                        .gap(6.0)
                        .center_y()
                        .flex_wrap()
                        .child(
                            ui_components::status_pill(
                                receipt.stage.label(),
                                Some(stage_icon(receipt.stage, receipt.status)),
                                stage_tone(receipt.status),
                                kit,
                            )
                            .label(format!(
                                "{} · {}",
                                receipt.stage.label(),
                                receipt.status.label()
                            )),
                        )
                        .child(quiet(receipt.status.label(), kit))
                        .children((!rows.is_empty()).then(|| quiet(rows, kit))),
                )
                .children(
                    receipt
                        .detail
                        .as_ref()
                        .map(|detail| quiet(detail, kit).wrap()),
                ),
        );
    }
    panel(body, preferences)
}

fn verification_signal(verification: Verification) -> (&'static Icon, StatusTone) {
    match verification {
        Verification::Verified => (&icons::CHECK, StatusTone::Ok),
        Verification::Observed => (&icons::OBSERVE, StatusTone::Info),
        Verification::Estimated => (&icons::MODELS, StatusTone::Warn),
        Verification::Inferred => (&icons::CONNECT, StatusTone::Warn),
        Verification::Unsupported => (&icons::ALERT, StatusTone::Warn),
        Verification::Rejected => (&icons::ALERT, StatusTone::Err),
        _ => (&icons::SHIELD_CHECK, StatusTone::Neutral),
    }
}

fn disclosure_header(
    id: &str,
    glyph: &'static Icon,
    title: String,
    expanded: bool,
    toggle: impl Fn(&mut State) + Clone + 'static,
    kit: &Kit,
) -> El {
    let activate = toggle.clone();
    rune::row()
        .key(id.to_owned())
        .role("button")
        .label(title.clone())
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 0.0, kit.c.border_focus)
        .hover(kit.c.layer_02)
        .w_full()
        .min_w(0.0)
        .min_h(28.0)
        .px(5.0)
        .center_y()
        .gap(6.0)
        .radius(4.0)
        .child(
            rune::icon(
                if expanded {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                },
                12.0,
            )
            .color(kit.c.text_muted)
            .a11y_hidden(),
        )
        .child(
            rune::icon(glyph, 14.0)
                .color(StatusTone::Accent.fg())
                .a11y_hidden(),
        )
        .child(
            rune::text(title)
                .font(kit.ty.small_medium)
                .color(kit.c.text_base)
                .min_w(0.0)
                .grow(1.0)
                .wrap(),
        )
        .on_press(activate)
        .on_key(move |state: &mut State, event, tx| {
            if event.key == rune::Key::Enter && event.mods == rune::Mods::default() {
                if !tx.key_repeat() {
                    toggle(state);
                }
                true
            } else {
                false
            }
        })
}

fn findings_view(
    state: &State,
    run: &AnalysisRun,
    compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    const FILTERS: [Verification; 6] = [
        Verification::Observed,
        Verification::Estimated,
        Verification::Inferred,
        Verification::Verified,
        Verification::Unsupported,
        Verification::Rejected,
    ];
    let options: Vec<String> = std::iter::once("All states".to_owned())
        .chain(FILTERS.iter().map(|status| status.label().to_owned()))
        .collect();
    let verification = state.analysis.verification_filter;
    let verification_icon =
        verification.map_or(&icons::SHIELD_CHECK, |status| verification_signal(status).0);
    let lens_filter = state.analysis.lens_filter;
    let lens_icon = lens_filter.map_or(&icons::APPS, |lens| identity(lens).0);
    let lens_options: Vec<String> = std::iter::once("All apps".to_owned())
        .chain(Lens::ALL.into_iter().map(|lens| lens.label().to_owned()))
        .collect();
    let mut findings = rune::col()
        .key("analysis-findings-panel")
        .w_full()
        .min_w(0.0)
        .gap(7.0)
        .child(
            rune::row()
                .key("analysis-findings")
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(glyph_label(
                    &icons::SOURCES,
                    heading("Findings", kit).role("heading"),
                    kit,
                ))
                .children((!run.findings.is_empty()).then(|| {
                    picker(
                        state,
                        ("analysis-finding-filter", "Verification", verification_icon),
                        &options,
                        verification.map(Verification::label),
                        |state, label| {
                            state.analysis.verification_filter =
                                FILTERS.into_iter().find(|status| status.label() == label);
                        },
                        kit,
                        layers,
                    )
                }))
                .children(
                    (run.mode == RunMode::Full
                        && run.findings.iter().any(|finding| finding.lens.is_some()))
                    .then(|| {
                        picker(
                            state,
                            ("analysis-lens-filter", "Filter by app", lens_icon),
                            &lens_options,
                            lens_filter.map(Lens::label),
                            |state, label| {
                                state.analysis.lens_filter =
                                    Lens::ALL.into_iter().find(|lens| lens.label() == label);
                            },
                            kit,
                            layers,
                        )
                    }),
                ),
        );
    let mut shown = 0;
    for (index, finding) in run.findings.iter().enumerate() {
        if state
            .analysis
            .verification_filter
            .is_some_and(|filter| filter != finding.verification)
            || state
                .analysis
                .lens_filter
                .is_some_and(|filter| finding.lens.is_some_and(|lens| lens != filter))
        {
            continue;
        }
        findings = findings.child(finding_row(
            state,
            run,
            index,
            finding,
            compact,
            preferences,
            kit,
        ));
        shown += 1;
    }
    if shown == 0 {
        let empty = if !run.findings.is_empty() {
            "No matching findings"
        } else if analysis::active(run) {
            "Awaiting findings…"
        } else {
            "No findings · See stage receipts"
        };
        findings = findings.child(quiet(empty, kit).key("analysis-no-findings").wrap());
    }
    panel(findings, preferences)
}

fn finding_row(
    state: &State,
    run: &AnalysisRun,
    index: usize,
    finding: &Finding,
    compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let id = format!("analysis-finding-{index}");
    let expanded = state.analysis.expanded.contains(&index);
    let title = finding.lens.map_or_else(
        || finding.title.clone(),
        |lens| format!("{} · {}", lens.label(), finding.title),
    );
    let glyph = finding
        .lens
        .map_or_else(|| stage_glyph(finding.stage), |lens| identity(lens).0);
    let (verification_icon, tone) = verification_signal(finding.verification);
    let mut item = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .padding(6.0)
        .radius(7.0)
        .fill(kit.c.surface_base)
        .child(
            rune::row()
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(
                    disclosure_header(
                        &id,
                        glyph,
                        title,
                        expanded,
                        move |state: &mut State| {
                            if !state.analysis.expanded.remove(&index) {
                                state.analysis.expanded.insert(index);
                            }
                        },
                        kit,
                    )
                    .max_w(if compact { 360.0 } else { 600.0 }),
                )
                .child(ui_components::status_pill(
                    finding.verification.label(),
                    Some(verification_icon),
                    tone,
                    kit,
                )),
        );
    item = item.child(quiet(counts::detail(finding, run.lens), kit).wrap());
    if !expanded {
        return item;
    }
    let mut details = rune::col()
        .key(format!("{id}-details"))
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .transition(if preferences.reduced_motion {
            rune::Transition::none()
        } else {
            rune::Transition::opacity()
        })
        .child(glyph_label(
            stage_glyph(finding.stage),
            quiet(
                format!(
                    "{} · {} · Revision {}",
                    finding.stage.label(),
                    finding.method,
                    run.scope.revision
                ),
                kit,
            )
            .wrap_anywhere()
            .shrink(),
            kit,
        ));
    if let Some(coverage) = finding_coverage(run.lens, finding) {
        details = details.child(quiet(coverage, kit).wrap());
    }
    for reason in &finding.limitations {
        details = details.child(glyph_label(
            &icons::ALERT,
            quiet(reason, kit).wrap_anywhere().shrink(),
            kit,
        ));
    }
    if state.analysis_evidence_revision_changed(run) {
        return item.child(
            details.child(
                quiet("Source evidence is unavailable for this revision.", kit)
                    .key(format!("{id}-evidence-unavailable"))
                    .role("status")
                    .wrap(),
            ),
        );
    }
    let selected = state.analysis.product_modal.as_ref().and_then(|modal| {
        if modal.view == ProductView::Evidence
            && modal.finding == Some(index)
            && matches!(&modal.run, Load::Ready(shown) if shown.job_id == run.job_id)
        {
            modal.mark
        } else {
            None
        }
    });
    let mark = finding
        .chart
        .as_ref()
        .and_then(|chart| chart.marks.get(selected?));
    if let (Some(mark), Some(chart)) = (mark, &finding.chart) {
        details = details.child(
            line(visuals::mark_description(mark, chart), kit)
                .key("analysis-selected-mark")
                .wrap(),
        );
    }
    details = details.children(comparison_totals(index, finding, mark, kit));
    if let Some(data) = &finding.data {
        details = details.child(match data {
            FindingData::Table { columns, rows } => value_table(
                columns,
                rows,
                compact,
                if finding.chart.is_some() {
                    mark.and_then(|mark| mark.table_row)
                } else {
                    selected
                },
                kit,
            ),
            FindingData::Graph { nodes, edges } => graph(nodes, edges, selected, kit),
            _ => quiet("Result format unavailable", kit),
        });
    }
    let mut cited: Vec<&String> = if let Some(mark) = mark {
        mark.evidence.iter().collect()
    } else if let Some(FindingData::Graph { edges, .. }) = &finding.data {
        selected
            .and_then(|index| edges.get(index))
            .map_or_else(Vec::new, |edge| {
                finding
                    .evidence
                    .iter()
                    .filter(|id| **id == edge.from || **id == edge.to)
                    .collect()
            })
    } else {
        Vec::new()
    };
    let related = cited.len();
    if related == 2
        && matches!(
            finding.lens.unwrap_or(run.lens),
            Lens::Resolve | Lens::EntityLinkReview
        )
    {
        if let (Some(Load::Ready(first)), Some(Load::Ready(second))) = (
            state.analysis.evidence.get(cited[0]),
            state.analysis.evidence.get(cited[1]),
        ) {
            let fields = evidence_fields(state, run, first.values.len());
            let rows: Vec<_> = fields
                .into_iter()
                .zip(first.values.iter().zip(&second.values))
                .filter(|(field, _)| {
                    run.scope.fields.is_empty() || run.scope.fields.contains(field)
                })
                .map(|(field, (left, right))| {
                    vec![
                        field,
                        left.clone().unwrap_or_else(|| "Missing".to_owned()),
                        right.clone().unwrap_or_else(|| "Missing".to_owned()),
                    ]
                })
                .collect();
            if !rows.is_empty() {
                details = details
                    .child(heading("Compare source records", kit).wrap())
                    .child(
                        value_table(
                            &["Field".to_owned(), first.id.clone(), second.id.clone()],
                            &rows,
                            compact,
                            None,
                            kit,
                        )
                        .key("analysis-candidate-comparison"),
                    );
            }
        }
    }
    for id in &finding.evidence {
        if !cited.contains(&id) {
            cited.push(id);
        }
    }
    for (row_index, row_id) in cited.into_iter().enumerate() {
        if selected.is_some() && row_index == related {
            details = details.child(quiet("Examples from the finding", kit).wrap());
        }
        let read = row_id.clone();
        let key = format!("{id}-evidence-{row_index}");
        let mut evidence = rune::col().gap(4.0).w_full().min_w(0.0);
        match state.analysis.evidence.get(row_id) {
            Some(Load::Ready(row)) => {
                let fields = evidence_fields(state, run, row.values.len());
                let values = row
                    .values
                    .iter()
                    .map(|value| value.clone().unwrap_or_else(|| "Missing".to_owned()))
                    .collect();
                evidence = evidence
                    .child(glyph_label(
                        &icons::SOURCES,
                        heading(format!("Source row {}", row.id), kit)
                            .key(format!("{key}-row"))
                            .wrap(),
                        kit,
                    ))
                    .child(value_table(&fields, &[values], true, None, kit));
            }
            Some(Load::Loading) => {
                evidence = evidence.child(glyph_label(
                    &icons::STOPWATCH,
                    quiet(format!("Loading row {row_id}…"), kit)
                        .role("status")
                        .wrap(),
                    kit,
                ));
            }
            previous => {
                if let Some(Load::Failed(error)) = previous {
                    evidence = evidence.child(glyph_label(
                        &icons::ALERT,
                        line(error, kit).role("alert").wrap(),
                        kit,
                    ));
                }
                evidence = evidence.child(
                    ActionButton::new(format!(
                        "{} {row_id}",
                        if previous.is_some() {
                            "Retry row"
                        } else {
                            "Source row"
                        }
                    ))
                    .key(key)
                    .icon(if previous.is_some() {
                        &icons::REFRESH
                    } else {
                        &icons::SOURCES
                    })
                    .on_press(move |state: &mut State| state.read_analysis_evidence(read.clone()))
                    .build(kit, preferences, None),
                );
            }
        }
        details = details.child(evidence);
    }
    item.child(details)
}

fn evidence_fields(state: &State, run: &AnalysisRun, count: usize) -> Vec<String> {
    match &state.analysis.profile {
        Load::Ready(profile)
            if profile.key == run.scope.dataset && profile.revision == run.scope.revision =>
        {
            profile.fields.clone()
        }
        _ => (1..=count).map(|index| format!("Column {index}")).collect(),
    }
}

fn value_table(
    columns: &[String],
    rows: &[Vec<String>],
    compact: bool,
    selected: Option<usize>,
    kit: &Kit,
) -> El {
    let stacked = compact || columns.len() > 5;
    let mut body = rune::col()
        .role("table")
        .label("Recorded values")
        .w_full()
        .min_w(0.0)
        .gap(4.0);
    if !stacked {
        body = body.child(columns.iter().fold(
            rune::row().gap(5.0).w_full().role("row"),
            |row, column| {
                row.child(
                    rune::text(column)
                        .role("columnheader")
                        .min_w(0.0)
                        .grow(1.0)
                        .shrink()
                        .wrap_anywhere()
                        .font(kit.ty.small_medium)
                        .color(kit.c.text_base),
                )
            },
        ));
    }
    let selected = selected.filter(|&index| index < rows.len());
    let indices = selected
        .into_iter()
        .chain((0..rows.len()).filter(|&index| selected != Some(index)));
    for row_index in indices {
        let row = &rows[row_index];
        let mut record = if stacked { rune::col() } else { rune::row() }
            .role("row")
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .padding(5.0)
            .radius(4.0)
            .fill(kit.c.layer_02);
        if selected == Some(row_index) {
            record = record
                .key("analysis-selected-evidence-row")
                .label("Selected evidence row")
                .border(1.0, kit.c.border_focus);
        }
        for (index, value) in row.iter().enumerate() {
            let label = if stacked {
                format!(
                    "{} · {value}",
                    columns.get(index).map_or("Value", String::as_str)
                )
            } else {
                value.clone()
            };
            record = record.child(
                quiet(label, kit)
                    .role("cell")
                    .min_w(0.0)
                    .grow(1.0)
                    .shrink()
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        body = body.child(record);
    }
    body
}

fn graph(nodes: &[GraphNode], edges: &[GraphEdge], selected: Option<usize>, kit: &Kit) -> El {
    let node_name = |id: &str| {
        nodes
            .iter()
            .find(|node| node.id == id)
            .map_or_else(|| id.to_owned(), |node| node.label.clone())
    };
    let mut graph = rune::col()
        .role("list")
        .label("Scoped relationships")
        .key("analysis-relationship-view")
        .w_full()
        .min_w(0.0)
        .gap(5.0);
    for (index, edge) in edges.iter().enumerate() {
        let (icon, label, tone) = match edge.kind {
            GraphEdgeKind::Recorded => (&icons::CONNECT, "Recorded", StatusTone::Accent),
            GraphEdgeKind::SharedAttribute => (&icons::ROLES, "Shared attribute", StatusTone::Info),
            GraphEdgeKind::Candidate => (&icons::OBSERVE, "Candidate", StatusTone::Warn),
            _ => (&icons::BRAIN, "Relationship", StatusTone::Neutral),
        };
        let from = node_name(&edge.from);
        let to = node_name(&edge.to);
        let connector = rune::row()
            .h(1.0)
            .w(24.0)
            .border(1.0, tone.fg())
            .a11y_hidden();
        let row = rune::row()
            .role("listitem")
            .label(visuals::relationship_label(edge.kind, &from, &to))
            .center_y()
            .gap(6.0)
            .flex_wrap()
            .w_full()
            .min_w(0.0)
            .child(quiet(from, kit).wrap())
            .child(if edge.kind == GraphEdgeKind::Candidate {
                connector.border_dash(3.0, 2.0)
            } else {
                connector
            })
            .child(quiet(to, kit).wrap())
            .child(ui_components::status_pill(label, Some(icon), tone, kit));
        graph = graph.child(if selected == Some(index) {
            row.key("analysis-selected-evidence-edge")
                .padding(4.0)
                .radius(4.0)
                .border(1.0, kit.c.border_focus)
        } else {
            row
        });
    }
    if edges.is_empty() {
        graph = graph.child(quiet("No relationships in scope", kit));
    }
    graph
}
