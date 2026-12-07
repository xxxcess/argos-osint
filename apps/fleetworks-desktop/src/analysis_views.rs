//! Dataset import, the shared analytical app surface, and evidence review.

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use rune::Cx;
use rune::El;
use rune::Icon;
use rune_kit::Kit;
use rune_kit::SegmentedControl;
use rune_kit::Select;

use crate::accessibility::ViewPreferences;
use crate::analysis;
use crate::analysis::AppPage;
use crate::analysis::DataPage;
use crate::analysis::FieldRole;
use crate::app::Load;
use crate::app::State;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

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
        _ => (&icons::APPS, "Dataset analysis", "Dataset"),
    }
}

fn panel(body: El, preferences: ViewPreferences) -> El {
    material::glass_panel(
        body.w_full().min_w(0.0).padding(10.0).radius(8.0),
        preferences,
    )
}

fn avatar(icon: &'static Icon, kit: &Kit) -> El {
    rune::row()
        .size(40.0, 40.0)
        .center()
        .radius(20.0)
        .fill(kit.c.layer_01)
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
                        state.open_analysis_apps(Some(lens), tx)
                    })
                    .build(kit, preferences, None),
            ),
        preferences,
    )
}

pub(crate) fn catalog_rows(
    state: &State,
    prefix: &str,
    show_health: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Vec<El> {
    if !state.analysis_supported() {
        return Vec::new();
    }
    match &state.analysis.datasets {
        Load::Ready(_) => Lens::ALL
            .into_iter()
            .map(|lens| lens_row(state, lens, prefix, preferences, kit))
            .collect(),
        Load::Failed(error) if show_health => vec![status_retry(
            "analysis-catalog-error",
            error,
            "Retry analysis catalog",
            State::refresh_analysis_catalog,
            preferences,
            kit,
        )],
        _ if show_health => vec![quiet("Checking dataset analysis…", kit)
            .key("analysis-catalog-loading")
            .role("status")],
        _ => Vec::new(),
    }
}

pub(crate) fn collection_avatar(kit: &Kit) -> El {
    rune::col()
        .key("analysis-data-collection")
        .role("button")
        .label("Datasets")
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .items_center()
        .w(86.0)
        .gap(6.0)
        .padding(6.0)
        .radius(8.0)
        .hover(kit.c.layer_02)
        .child(avatar(&icons::DATA, kit).a11y_hidden())
        .child(heading("Datasets", kit).a11y_hidden())
        .on_press_tx(State::open_analysis_datasets)
}

pub(crate) fn import_button(
    state: &State,
    key: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    ActionButton::new("Import CSV")
        .key(key)
        .icon(&icons::PAPERCLIP)
        .disabled(!state.analysis_can_import())
        .on_press_tx(State::open_analysis_import)
        .build(kit, preferences, None)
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

pub(crate) fn data_page(state: &State, cx: &Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let content = match state.analysis.data {
        Some(DataPage::Import) => import_page(state, preferences, kit),
        Some(DataPage::Profile) => profile_page(state, preferences, kit),
        _ => datasets_page(state, preferences, kit),
    };
    crate::views::scroll(content, "analysis-data-scroll")
}

fn data_header(title: &str, icon: &'static Icon, preferences: ViewPreferences, kit: &Kit) -> El {
    rune::row()
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .w_full()
        .child(back_button(
            "Back to Data",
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
    let count = profile
        .row_count
        .map_or_else(String::new, |count| format!(" · {count} records"));
    format!(
        "{} · {} fields{count}",
        source_kind(&profile.key).1,
        profile.fields.len()
    )
}

fn datasets_page(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut body = rune::col()
        .key("analysis-datasets")
        .w_full()
        .gap(8.0)
        .child(data_header("Datasets", &icons::DATA, preferences, kit))
        .child(import_button(
            state,
            "analysis-import-entry",
            preferences,
            kit,
        ));
    match &state.analysis.datasets {
        Load::Ready(datasets) => {
            let mut list = rune::col()
                .key("analysis-dataset-list")
                .role("list")
                .gap(6.0)
                .w_full();
            for (index, dataset) in datasets.iter().enumerate() {
                let key = dataset.key.clone();
                list = list.child(panel(
                    rune::row()
                        .gap(8.0)
                        .center_y()
                        .role("listitem")
                        .min_w(0.0)
                        .child(avatar(source_kind(&dataset.key).0, kit))
                        .child(
                            rune::col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(2.0)
                                .child(heading(dataset.title.clone(), kit).wrap())
                                .child(quiet(profile_summary(dataset), kit).wrap()),
                        )
                        .child(
                            ActionButton::new("Open")
                                .icon(&icons::CHEVRON_RIGHT)
                                .key(format!("analysis-dataset-{index}"))
                                .on_press_tx(move |state: &mut State, tx| {
                                    state.open_analysis_profile(key.clone(), tx)
                                })
                                .build(kit, preferences, None),
                        ),
                    preferences,
                ));
            }
            if datasets.is_empty() {
                list = list.child(quiet("Import a CSV to add a dataset.", kit));
            }
            body.child(list)
        }
        Load::Failed(error) => body.child(status_retry(
            "analysis-catalog-error",
            error,
            "Retry",
            State::refresh_analysis_catalog,
            preferences,
            kit,
        )),
        _ => {
            body = body.child(
                quiet("Loading datasets…", kit)
                    .key("analysis-datasets-loading")
                    .role("status"),
            );
            body
        }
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
        .child(quiet("UTF-8 CSV or TSV · Header row required · 1 GB max", kit).wrap())
        .child(
            rune::row()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    ActionButton::new("Choose CSV")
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
                        .wrap()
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
                            if !state.analysis.csv.uploading {
                                state.analysis.csv.delimiter = DELIMITERS[index];
                            }
                        })
                        .build(kit),
                ),
        )
        .child(
            ActionButton::new("Import dataset")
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
            glyph_label(
                &icons::STOPWATCH,
                quiet("Validating file…", kit).role("status"),
                kit,
            )
            .key("analysis-import-progress"),
        );
    }
    if let Some(error) = &csv.error {
        options = options
            .child(glyph_label(
                &icons::ALERT,
                line(error, kit)
                    .role("alert")
                    .key("analysis-import-error")
                    .wrap(),
                kit,
            ))
            .child(quiet("Reselect the file or set its delimiter.", kit).wrap());
    }
    rune::col()
        .key("analysis-import")
        .w_full()
        .gap(9.0)
        .child(data_header(
            "Import CSV",
            &icons::PAPERCLIP,
            preferences,
            kit,
        ))
        .child(panel(options, preferences))
}

fn profile_page(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut body = rune::col()
        .key("analysis-profile")
        .w_full()
        .gap(8.0)
        .child(data_header(
            "Dataset profile",
            &icons::DATA,
            preferences,
            kit,
        ));
    match &state.analysis.profile {
        Load::Ready(profile) => {
            body = body.child(panel(
                rune::col()
                    .gap(8.0)
                    .child(
                        rune::row()
                            .gap(10.0)
                            .center_y()
                            .flex_wrap()
                            .child(avatar(source_kind(&profile.key).0, kit))
                            .child(
                                rune::col()
                                    .min_w(0.0)
                                    .grow(1.0)
                                    .gap(2.0)
                                    .child(
                                        heading(profile.title.clone(), kit)
                                            .key("analysis-profile-title")
                                            .wrap(),
                                    )
                                    .child(quiet(profile_summary(profile), kit).wrap()),
                            )
                            .child(
                                ActionButton::new("Analyze")
                                    .key("analysis-profile-analyze")
                                    .icon(&icons::OBSERVE)
                                    .finish(MetalFinish::GoldCta)
                                    .on_press_tx(|state: &mut State, tx| {
                                        state.open_analysis_apps(None, tx)
                                    })
                                    .build(kit, preferences, None),
                            )
                            .child(
                                ActionButton::new("Run full analysis")
                                    .key("analysis-profile-full")
                                    .icon(&icons::APPS)
                                    .disabled(!state.analysis_can_run())
                                    .on_press_tx(|state: &mut State, tx| {
                                        state.open_analysis_apps(Some(Lens::Spectrum), tx);
                                        state.submit_analysis_run(RunMode::Full);
                                    })
                                    .build(kit, preferences, None),
                            ),
                    )
                    .child(
                        quiet(format!("Revision {}", profile.revision), kit)
                            .key("analysis-profile-revision")
                            .wrap(),
                    )
                    .child(glyph_label(&icons::MODELS, quiet("Fields", kit), kit))
                    .child(profile.fields.iter().fold(
                        rune::row().gap(5.0).flex_wrap().w_full(),
                        |row, field| {
                            row.child(
                                quiet(field.clone(), kit)
                                    .px(5.0)
                                    .py(2.0)
                                    .radius(4.0)
                                    .fill(kit.c.layer_02)
                                    .wrap(),
                            )
                        },
                    )),
                preferences,
            ));
            body
        }
        Load::Failed(error) => body.child(status_retry(
            "analysis-profile-error",
            error,
            "Retry profile",
            State::retry_analysis_profile,
            preferences,
            kit,
        )),
        _ => body.child(
            quiet("Loading dataset profile…", kit)
                .key("analysis-profile-loading")
                .role("status"),
        ),
    }
}

fn close_apps(state: &mut State, tx: &mut rune::Tx) {
    state.analysis.close_apps();
    tx.focus("apps-list", tx.focus_visible());
}

pub(crate) fn apps_page(state: &State, cx: &Cx<State>, kit: &Kit, layers: &mut Vec<El>) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let compact = cx
        .layout_size("page-content")
        .is_some_and(|size| size[0] < 740.0);
    let body = match state.analysis.app {
        Some(AppPage::Lens(lens)) => lens_page(state, lens, compact, preferences, kit, layers),
        _ => chooser(state, preferences, kit),
    };
    crate::views::scroll(body, "analysis-app-scroll")
}

fn app_header(
    title: &str,
    icon: &'static Icon,
    purpose: Option<&str>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    rune::row()
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .child(back_button(
            "Back to Apps",
            "analysis-app-back",
            close_apps,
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
                        .children(purpose.map(|purpose| quiet(purpose, kit).wrap())),
                ),
        )
}

fn chooser(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let (title, icon) = if let Load::Ready(profile) = &state.analysis.profile {
        (profile.title.as_str(), source_kind(&profile.key).0)
    } else {
        ("Analyze dataset", &icons::APPS)
    };
    let mut body = rune::col()
        .key("analysis-choose-app")
        .w_full()
        .gap(8.0)
        .child(app_header(title, icon, None, preferences, kit));
    if state.analysis.job_reading {
        return body.child(glyph_label(
            &icons::STOPWATCH,
            quiet("Opening analysis job…", kit).role("status"),
            kit,
        ));
    }
    if let Some(error) = &state.analysis.error {
        body = body.child(line(error, kit).role("alert").wrap());
    }
    body.children(catalog_rows(
        state,
        "analysis-choose",
        true,
        preferences,
        kit,
    ))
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

fn dataset_picker(state: &State, kit: &Kit, layers: &mut Vec<El>) -> El {
    let choices = if let Load::Ready(datasets) = &state.analysis.datasets {
        datasets
            .iter()
            .enumerate()
            .map(|(index, profile)| {
                (
                    if datasets
                        .iter()
                        .filter(|item| item.title == profile.title)
                        .take(2)
                        .count()
                        > 1
                    {
                        format!("{} · {}", profile.title, index + 1)
                    } else {
                        profile.title.clone()
                    },
                    profile.key.clone(),
                )
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let current = state
        .analysis
        .scope
        .as_ref()
        .and_then(|scope| choices.iter().find(|(_, key)| key == &scope.dataset))
        .map(|(label, _)| label.clone());
    let options: Vec<String> = choices.iter().map(|(label, _)| label.clone()).collect();
    picker(
        state,
        ("analysis-dataset-picker", "Choose dataset", &icons::DATA),
        &options,
        current.as_deref(),
        move |state, label| {
            if let Some((_, key)) = choices.iter().find(|(option, _)| option == label) {
                state.select_analysis_dataset(key.clone());
            }
        },
        kit,
        layers,
    )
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
        Lens::Oracle => (FieldRole::Target, "Target field", &icons::OBSERVE),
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
        && !matches!(state.analysis.profile, Load::Loading | Load::Failed(_))
        && state.analysis.scope.is_some();
    let mut panel = rune::col().key("analysis-run-actions").w_full().gap(6.0);
    if let Some(reason) = missing {
        panel = panel.child(
            ui_components::status_pill(reason, Some(&icons::ALERT), StatusTone::Warn, kit)
                .key("analysis-prerequisite"),
        );
    }
    if let Some(active) = state
        .analysis
        .run
        .as_ref()
        .filter(|run| analysis::active(run))
    {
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
    if state.analysis.confirmation {
        let Some(scope) = state.analysis.scope.as_ref() else {
            return panel;
        };
        let fields = if scope.fields.is_empty() {
            "All fields".to_owned()
        } else {
            format!("{} selected fields", scope.fields.len())
        };
        let mut detail = rune::col()
            .key("analysis-full-confirmation")
            .role("group")
            .label("Confirm full analysis")
            .w_full()
            .gap(6.0)
            .child(glyph_label(
                &icons::APPS,
                heading("Run full analysis?", kit),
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
                source.push_str(&format!(" · {count} source records"));
            }
            detail = detail.child(choices);
        }
        detail = detail.child(glyph_label(&icons::DATA, quiet(source, kit).wrap(), kit));
        detail = detail.child(quiet("Skipped stages include a reason.", kit).wrap());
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
            ActionButton::new("Run stage")
                .key("analysis-run-stage")
                .icon(identity(lens).0)
                .finish(MetalFinish::GoldCta)
                .disabled(!ready || busy || missing.is_some())
                .on_press(move |state: &mut State| state.submit_analysis_run(RunMode::Stage(stage)))
                .build(kit, preferences, None)
                .description(stage_help.clone())
                .help(stage_help),
        )
        .child(
            ActionButton::new("Continue pipeline")
                .key("analysis-run-continue")
                .icon(&icons::ROUTE)
                .disabled(!ready || busy)
                .on_press(|state: &mut State| state.submit_analysis_run(RunMode::Continue))
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new("Run full analysis")
                .key("analysis-run-full")
                .icon(&icons::APPS)
                .disabled(!ready || busy)
                .on_press(|state: &mut State| state.submit_analysis_run(RunMode::Full))
                .build(kit, preferences, None),
        );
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
    let mut body = rune::col()
        .key(format!("analysis-lens-{}", lens.id()))
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(app_header(
            lens.label(),
            icon,
            Some(purpose),
            preferences,
            kit,
        ))
        .child(stage_ribbon(lens, run, kit));
    let mut form = rune::col().gap(8.0).w_full().min_w(0.0).child(
        rune::row()
            .gap(7.0)
            .center_y()
            .flex_wrap()
            .child(dataset_picker(state, kit, layers))
            .child(import_button(
                state,
                "analysis-app-import",
                preferences,
                kit,
            )),
    );
    match &state.analysis.profile {
        Load::Ready(profile) => {
            form = form
                .child(glyph_label(
                    source_kind(&profile.key).0,
                    quiet(
                        format!(
                            "{} · Revision {}",
                            profile_summary(profile),
                            profile.revision
                        ),
                        kit,
                    )
                    .wrap(),
                    kit,
                ))
                .children(if state.analysis.confirmation {
                    None
                } else {
                    field_picker(state, lens, profile, kit, layers)
                })
                .child(fields_picker(state, profile, kit));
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
    body = body.child(panel(form, preferences));
    if let Some(run) = run {
        let receipts = run_panel(run, preferences, kit);
        let findings = findings_view(state, run, compact, preferences, kit, layers);
        body = if analysis::active(run) || run.findings.is_empty() {
            body.child(receipts).child(findings)
        } else {
            body.child(findings).child(receipts)
        };
    }
    body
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
            format!("{} / {total} records", receipt.rows_read)
        } else if receipt.rows_read > 0 {
            format!("{} records read", receipt.rows_read)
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
        .fill(kit.c.layer_01)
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
    item = item.child(quiet(&finding.detail, kit).wrap());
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
            .wrap(),
            kit,
        ));
    if let Some(count) = finding.denominator {
        details = details.child(quiet(format!("{count} records in scope"), kit));
    }
    for reason in &finding.limitations {
        details = details.child(glyph_label(&icons::ALERT, quiet(reason, kit).wrap(), kit));
    }
    if let Some(data) = &finding.data {
        details = details.child(match data {
            FindingData::Table { columns, rows } => value_table(columns, rows, compact, kit),
            FindingData::Graph { nodes, edges } => graph(nodes, edges, kit),
            _ => quiet("Result format unavailable", kit),
        });
    }
    for (row_index, row_id) in finding.evidence.iter().enumerate() {
        let read = row_id.clone();
        let key = format!("{id}-evidence-{row_index}");
        let mut evidence = rune::col().gap(4.0).w_full().min_w(0.0);
        match state.analysis.evidence.get(row_id) {
            Some(Load::Ready(row)) => {
                let fields = match &state.analysis.profile {
                    Load::Ready(profile)
                        if profile.key == run.scope.dataset
                            && profile.revision == run.scope.revision =>
                    {
                        profile.fields.clone()
                    }
                    _ => (1..=row.values.len())
                        .map(|index| format!("Column {index}"))
                        .collect(),
                };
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
                    .child(value_table(&fields, &[values], true, kit));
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

fn value_table(columns: &[String], rows: &[Vec<String>], compact: bool, kit: &Kit) -> El {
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
                        .wrap()
                        .font(kit.ty.small_medium)
                        .color(kit.c.text_base),
                )
            },
        ));
    }
    for row in rows {
        let mut record = if stacked { rune::col() } else { rune::row() }
            .role("row")
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .padding(5.0)
            .radius(4.0)
            .fill(kit.c.layer_02);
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
                    .wrap()
                    .selectable(true),
            );
        }
        body = body.child(record);
    }
    body
}

fn graph(nodes: &[GraphNode], edges: &[GraphEdge], kit: &Kit) -> El {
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
    for edge in edges {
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
        graph = graph.child(
            rune::row()
                .role("listitem")
                .label(format!("{from} to {to} · {label}"))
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
                .child(ui_components::status_pill(label, Some(icon), tone, kit)),
        );
    }
    if edges.is_empty() {
        graph = graph.child(quiet("No relationships in scope", kit));
    }
    graph
}
