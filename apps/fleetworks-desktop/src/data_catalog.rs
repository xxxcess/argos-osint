//! The Data catalog filters authorized dataset descriptors locally.

use std::cell::Cell;
use std::rc::Rc;

use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::MAX_CSV_DATASETS;
use rune::El;
use rune::Icon;
use rune::TextEdit;
use rune::Tx;
use rune_kit::Collapsible;
use rune_kit::Kit;
use rune_kit::TextInput;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::icons;
use crate::search_catalog::ACTOR_CATALOG_TRIGGER;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::views;
use crate::workspace_navigation::WorkspaceRoute;

pub(crate) const FILTER: &str = "data-name-filter";
#[cfg(test)]
pub(crate) const FILTER_INPUT: &str = "data-name-filter/value/input";
pub(crate) const INGEST: &str = "analysis-data-ingest";
pub(crate) const VIGIL_COLLECTION: &str = "watch-collection";
const SCROLL: &str = "data-catalog-scroll";

pub(crate) enum CatalogOpener {
    Dataset(DatasetKey),
    Ingest,
}

pub(crate) struct DataCatalog {
    filter: TextEdit,
    scroll: Rc<Cell<f32>>,
    revision_open: Option<String>,
    pub(crate) analysis_opener: Option<CatalogOpener>,
    pub(crate) refresh_error: Option<String>,
}

impl Default for DataCatalog {
    fn default() -> Self {
        Self {
            filter: TextEdit::new(""),
            scroll: Rc::default(),
            revision_open: None,
            analysis_opener: None,
            refresh_error: None,
        }
    }
}

fn matches_name(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(filter)
}

fn matches_vigil(filter: &str) -> bool {
    ["Vigil", "Watch", "Watcher"]
        .into_iter()
        .any(|name| matches_name(name, filter))
}

fn csv_datasets(state: &State) -> impl Iterator<Item = (&str, &DatasetRef)> {
    let datasets = match &state.analysis.datasets {
        Load::Ready(datasets) if state.analysis_supported() => datasets.as_slice(),
        _ => &[],
    };
    datasets.iter().filter_map(|dataset| match &dataset.key {
        DatasetKey::Csv { id } => Some((id.as_str(), dataset)),
        _ => None,
    })
}

fn csv_row_key(id: &str) -> String {
    format!("analysis-dataset-{id}")
}

impl State {
    pub(crate) fn fixture_filter_datasets(&mut self, value: &str) {
        if self.fixture {
            self.data_catalog.filter.replace_text(value);
        }
    }

    fn reset_catalog_scroll(&mut self, tx: &mut Tx) {
        self.data_catalog.scroll.set(0.0);
        tx.scroll_to_y(SCROLL, 0.0);
    }

    pub(crate) fn data_catalog_open(&self) -> bool {
        self.page == Page::Brain
            && !self.actor_catalog_open
            && !self.bbk.data_open
            && !self.watch.visible()
            && (!self.analysis_supported()
                || self.analysis.data.is_none()
                || self.workspace_destination == Some(WorkspaceRoute::Collections))
    }

    pub(crate) fn restore_data_catalog(&self, opener: Option<&CatalogOpener>, tx: &mut Tx) {
        let filter = self.data_catalog.filter.text.trim().to_lowercase();
        let focus = match opener {
            Some(CatalogOpener::Ingest) if self.analysis_can_import() => Some(INGEST.to_owned()),
            Some(CatalogOpener::Dataset(DatasetKey::Actors))
                if self.workspace_destination != Some(WorkspaceRoute::Collections)
                    && matches_name("Actors", &filter) =>
            {
                Some(ACTOR_CATALOG_TRIGGER.to_owned())
            }
            Some(CatalogOpener::Dataset(DatasetKey::Bbk { .. }))
                if self.workspace_destination != Some(WorkspaceRoute::Collections)
                    && self.apps_supported()
                    && matches_name("BBK", &filter) =>
            {
                Some(crate::bbk_timeline::BBK_COLLECTION_TRIGGER.to_owned())
            }
            Some(CatalogOpener::Dataset(DatasetKey::Csv { id })) => csv_datasets(self)
                .any(|(candidate, dataset)| {
                    id == candidate && matches_name(&dataset.title, &filter)
                })
                .then(|| csv_row_key(id)),
            _ => None,
        };
        tx.focus(
            focus.unwrap_or_else(|| FILTER.to_owned()),
            tx.focus_visible(),
        );
        tx.scroll_to_y(SCROLL, self.data_catalog.scroll.get());
    }

    pub(crate) fn restore_watch_collection(&self, tx: &mut Tx) {
        let filter = self.data_catalog.filter.text.trim().to_lowercase();
        let focus = if self.watch_supported() && matches_vigil(&filter) {
            VIGIL_COLLECTION
        } else {
            FILTER
        };
        tx.scroll_to_y(SCROLL, self.data_catalog.scroll.get());
        tx.focus(focus, tx.focus_visible());
    }
}

pub(crate) fn view(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    catalog_view(state, preferences, kit, true, true)
}

pub(crate) fn datasets_view(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    catalog_view(state, preferences, kit, true, false)
}

pub(crate) fn collections_view(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    catalog_view(state, preferences, kit, false, true)
}

fn catalog_view(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    show_datasets: bool,
    show_collections: bool,
) -> El {
    let filter = state.data_catalog.filter.text.trim().to_lowercase();
    // Actors and BBK have dedicated tabs outside the combined catalog.
    let combined = show_datasets && show_collections;
    let actors = combined && matches_name("Actors", &filter);
    let bbk = combined && state.apps_supported() && matches_name("BBK", &filter);
    let watch = show_collections && state.watch_supported() && matches_vigil(&filter);
    let can_ingest = show_datasets && state.analysis_can_import();
    let title = if show_datasets {
        "Datasets"
    } else {
        "Collections"
    };
    let mut catalog = rune::col().w_full().gap(16.0);

    if actors || bbk || watch {
        let collections =
            avatar_grid("Data collections")
                .children(actors.then(|| {
                    collection_card(actors_avatar(kit), "Actor records", preferences, kit)
                }))
                .children(bbk.then(|| {
                    collection_card(
                        crate::bbk_timeline::collection_avatar(kit),
                        "Game sessions",
                        preferences,
                        kit,
                    )
                }))
                .children(watch.then(|| {
                    collection_card(
                        crate::watch::collection(kit),
                        "Retained observations",
                        preferences,
                        kit,
                    )
                }));
        catalog = catalog.child(section(
            "data-collections",
            "Source collections",
            collections,
            kit,
        ));
    }
    if show_collections && !show_datasets && filter.is_empty() && !state.watch_supported() {
        catalog = catalog.child(
            views::empty_workspace(
                &icons::WATCH,
                "No observation collections",
                "Vigil observations are unavailable on this workstation.",
                kit,
            )
            .role("status"),
        );
    }
    if show_datasets && !state.analysis_supported() {
        catalog = catalog.child(
            views::empty_workspace(
                &icons::DATA,
                "Dataset inventory is unavailable on this workstation.",
                "",
                kit,
            )
            .role("status"),
        );
    }

    let mut count = 0;
    let mut visible = 0;
    let mut datasets = rune::col()
        .w_full()
        .gap(4.0)
        .role("list")
        .label("Ingested datasets");
    for (id, dataset) in csv_datasets(state).filter(|_| show_datasets) {
        count += 1;
        if matches_name(&dataset.title, &filter) {
            visible += 1;
            datasets = datasets.child(csv_row(id, dataset, state, preferences, kit));
        }
    }

    if show_datasets && state.analysis_supported() {
        if visible > 0 {
            catalog = catalog.child(section(
                "analysis-ingested-datasets",
                "Ingested datasets",
                datasets,
                kit,
            ));
        } else if filter.is_empty() {
            let contents = match &state.analysis.datasets {
                Load::Ready(_) => views::empty_workspace(
                    &icons::DATA,
                    "No ingested datasets yet",
                    if can_ingest {
                        "Select Ingest CSV to add a dataset."
                    } else {
                        ""
                    },
                    kit,
                ),
                Load::Failed(_) => rune::el(),
                _ => loading(kit),
            };
            catalog = catalog.child(section(
                "analysis-ingested-datasets",
                "Ingested datasets",
                contents,
                kit,
            ));
        } else if !matches!(state.analysis.datasets, Load::Ready(_) | Load::Failed(_)) {
            catalog = catalog.child(loading(kit));
        }

        let error = match &state.analysis.datasets {
            Load::Failed(error) => Some(error.as_str()),
            _ => state.data_catalog.refresh_error.as_deref(),
        };
        if let Some(error) = error {
            catalog = catalog.child(
                rune::col()
                    .key("analysis-catalog-error")
                    .gap(6.0)
                    .child(views::line(error, kit).role("alert"))
                    .child(
                        ActionButton::new("Retry")
                            .key("analysis-catalog-error-retry")
                            .icon(&icons::REFRESH)
                            .on_press(State::refresh_analysis_catalog)
                            .build(kit, preferences, None),
                    ),
            );
        }
    }

    if !filter.is_empty()
        && !actors
        && !bbk
        && !watch
        && visible == 0
        && (!show_datasets
            || !state.analysis_supported()
            || matches!(state.analysis.datasets, Load::Ready(_)))
    {
        catalog = catalog.child(
            views::quiet(format!("No {} match this name", title.to_lowercase()), kit)
                .key("data-catalog-no-match")
                .role("status"),
        );
    }

    let offset = Rc::clone(&state.data_catalog.scroll);
    rune::el()
        .key("data-catalog")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(
            rune::col()
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(
                    rune::col()
                        .w_full()
                        .px(20.0)
                        .pt(18.0)
                        .gap(4.0)
                        .child(
                            rune::row()
                                .w_full()
                                .flex_wrap()
                                .center_y()
                                .gap(8.0)
                                .key("data-catalog-toolbar")
                                .child(views::heading(title, kit).role("heading"))
                                .child(rune::spacer())
                                .child(
                                    rune::col()
                                        .grow(1.0)
                                        .min_w(156.0)
                                        .max_w(300.0)
                                        .child(name_filter(state, !show_datasets, kit)),
                                )
                                .children(can_ingest.then(|| {
                                    ActionButton::new("Ingest CSV")
                                        .key(INGEST)
                                        .icon(&icons::PAPERCLIP)
                                        .on_press_tx(State::open_analysis_import)
                                        .build(kit, preferences, None)
                                })),
                        )
                        .children((count >= MAX_CSV_DATASETS).then(|| {
                            views::quiet(
                                format!("Name filter covers the {count} loaded datasets."),
                                kit,
                            )
                            .key("data-catalog-bound")
                        })),
                )
                .child(
                    views::scroll(catalog, SCROLL)
                        .on_scroll_offset(move |position| offset.set(position.offset[1])),
                ),
        )
}

fn name_filter(state: &State, collections_only: bool, kit: &Kit) -> El {
    let noun = if collections_only {
        "collections"
    } else {
        "datasets"
    };
    let field = TextInput::new(&state.data_catalog.filter)
        .label(format!("Filter {noun} by name"))
        .placeholder(format!("Filter {noun}"))
        .leading_icon(kit.glyph.search)
        .width(None)
        .on_edit(|state: &mut State| &mut state.data_catalog.filter)
        .on_change(State::reset_catalog_scroll);
    let field = if state.data_catalog.filter.text.is_empty() {
        field
    } else {
        field.clear_button().on_action(|state: &mut State, tx| {
            state.data_catalog.filter.replace_text("");
            state.reset_catalog_scroll(tx);
            tx.focus(FILTER, tx.focus_visible());
        })
    };
    field.build(kit).key(FILTER)
}

fn section(key: &str, label: &str, contents: El, kit: &Kit) -> El {
    rune::col()
        .key(key)
        .w_full()
        .gap(8.0)
        .child(views::heading(label, kit).role("heading"))
        .child(contents)
}

fn avatar_grid(label: &str) -> El {
    rune::row()
        .role("list")
        .label(label)
        .w_full()
        .gap(8.0)
        .flex_wrap()
}

fn collection_card(opener: El, kind: &str, preferences: ViewPreferences, kit: &Kit) -> El {
    crate::material::glass_panel(
        rune::row()
            .min_w(204.0)
            .max_w(336.0)
            .grow(1.0)
            .padding(4.0)
            .radius(8.0)
            .role("listitem")
            .child(
                opener
                    .description(kind.to_owned())
                    .child(views::quiet(kind, kit).min_w(0.0).grow(1.0).wrap_anywhere())
                    .child(
                        rune::icon(&icons::CHEVRON_RIGHT, 14.0)
                            .color(kit.c.text_muted)
                            .a11y_hidden(),
                    ),
            ),
        preferences,
    )
}

fn loading(kit: &Kit) -> El {
    views::quiet("Loading datasets…", kit)
        .key("analysis-datasets-loading")
        .role("status")
}

fn actors_avatar(kit: &Kit) -> El {
    avatar(ACTOR_CATALOG_TRIGGER, "Actors", &icons::BRAIN, 86.0, kit)
        .on_press_tx(State::open_actor_catalog)
}

fn csv_row(
    id: &str,
    dataset: &DatasetRef,
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let key = dataset.key.clone();
    // Only show metadata for this exact catalog entry. A previously opened
    // run may belong to an older revision, or to another dataset entirely.
    let rows = dataset.row_count.map_or_else(
        || "Rows unknown".to_owned(),
        |count| views::count_label(count, "row"),
    );
    let fields = views::count_label(dataset.fields.len() as u64, "field");
    let open = rune::row()
        .key(csv_row_key(id))
        .role("button")
        .label(dataset.title.clone())
        .description(format!(
            "{rows}, {fields}. Revision {}. Open in Studio",
            dataset.revision
        ))
        .help(dataset.title.clone())
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .w_full()
        .center_y()
        .padding(10.0)
        .gap(12.0)
        .radius(8.0)
        .fill(kit.c.surface_base)
        .hover(kit.c.layer_02)
        .child(
            rune::icon(&icons::PAPERCLIP, 16.0)
                .color(StatusTone::Accent.fg())
                .a11y_hidden(),
        )
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(views::heading(&dataset.title, kit).wrap_anywhere())
                .child(
                    rune::row()
                        .gap(8.0)
                        .flex_wrap()
                        .child(views::quiet(rows, kit))
                        .child(views::quiet(fields, kit)),
                )
                .a11y_hidden(),
        )
        .child(
            crate::ui_components::status_pill("Open in Studio", None, StatusTone::Neutral, kit)
                .a11y_hidden(),
        )
        .child(
            rune::icon(&icons::CHEVRON_RIGHT, 14.0)
                .color(kit.c.text_muted)
                .a11y_hidden(),
        )
        .on_press_tx(move |state: &mut State, tx| state.open_analysis_profile(key.clone(), tx));
    let mut schema = rune::col()
        .w_full()
        .gap(5.0)
        .child(views::quiet(format!("Revision {}", dataset.revision), kit).wrap_anywhere());
    for field in &dataset.fields {
        schema = schema.child(views::line(field, kit).wrap_anywhere());
    }
    let expanded = state.data_catalog.revision_open.as_deref() == Some(id);
    let selected = id.to_owned();
    let entry = rune::col()
        .w_full()
        .padding(3.0)
        .role("listitem")
        .child(open)
        .child(
            Collapsible::new("Revision & schema", expanded)
                .ghost()
                .child(schema)
                .on_toggle(move |state: &mut State| {
                    state.data_catalog.revision_open = (!expanded).then(|| selected.clone());
                })
                .build(kit)
                .key(format!("analysis-dataset-{id}-schema")),
        );
    crate::material::glass_panel(entry, preferences)
}

pub(crate) fn avatar(
    key: impl Into<String>,
    title: &str,
    icon: &'static Icon,
    width: f32,
    kit: &Kit,
) -> El {
    rune::row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .center_y()
        .w_full()
        .gap(8.0)
        .padding(8.0)
        .radius(8.0)
        .hover(kit.c.layer_02)
        .child(
            rune::row()
                .size(32.0, 32.0)
                .radius(8.0)
                .center()
                .fill(kit.c.surface_base)
                .border(1.0, StatusTone::Accent.border())
                .child(
                    rune::icon(icon, 17.0)
                        .color(StatusTone::Accent.fg())
                        .a11y_hidden(),
                ),
        )
        .child(
            views::heading(title, kit)
                .max_w(width - 12.0)
                .truncate()
                .a11y_hidden(),
        )
}

#[cfg(test)]
mod tests;
