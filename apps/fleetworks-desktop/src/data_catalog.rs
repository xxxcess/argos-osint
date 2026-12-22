//! Studio sources and locally filtered, authorized dataset descriptors.

use std::cell::Cell;
use std::rc::Rc;

use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::MAX_CSV_DATASETS;
use rune::El;
use rune::Icon;
use rune::TextEdit;
use rune::Tx;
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

    pub(crate) fn data_catalog_open(&self) -> bool {
        self.page == Page::Brain
            && !self.actor_catalog_open
            && !self.studio_app_data_open()
            && !self.analysis_product_visible()
            && (!self.analysis_supported() || self.analysis.data.is_none())
            && self.workspace_route() == WorkspaceRoute::Studio
    }

    pub(crate) fn restore_data_catalog(&self, opener: Option<&CatalogOpener>, tx: &mut Tx) {
        let filter = self.data_catalog.filter.text.trim().to_lowercase();
        let focus = match opener {
            Some(CatalogOpener::Ingest) if self.analysis_can_import() => Some(INGEST.to_owned()),
            Some(CatalogOpener::Dataset(DatasetKey::Actors)) if matches_name("Actors", &filter) => {
                Some(ACTOR_CATALOG_TRIGGER.to_owned())
            }
            Some(CatalogOpener::Dataset(DatasetKey::Bbk { .. })) if self.studio_bbk_supported() => {
                Some("studio-source-bbk".to_owned())
            }
            Some(CatalogOpener::Dataset(DatasetKey::Csv { id })) => csv_datasets(self)
                .any(|(candidate, dataset)| {
                    id == candidate && matches_name(&dataset.title, &filter)
                })
                .then(|| csv_row_key(id)),
            _ => None,
        };
        if let Some(focus) = focus {
            tx.scroll_to_y(SCROLL, self.data_catalog.scroll.get());
            tx.focus(focus, tx.focus_visible());
        } else {
            tx.scroll_into_view(FILTER);
            tx.focus(FILTER, tx.focus_visible());
        }
    }
}

pub(crate) fn studio_catalog(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    shortcuts: El,
) -> El {
    let filter = state.data_catalog.filter.text.trim().to_lowercase();
    let actors = matches_name("Actors", &filter);
    let can_ingest = state.analysis_can_import();
    let count = csv_datasets(state).count();
    let toolbar = rune::row()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(8.0)
        .key("data-catalog-toolbar")
        .child(
            rune::col()
                .gap(4.0)
                .grow(1.0)
                .min_w(156.0)
                .child(views::task_heading("Data collections", kit))
                .child(
                    views::quiet("Start with a source or continue an imported dataset.", kit)
                        .wrap(),
                ),
        )
        .children(can_ingest.then(|| {
            ActionButton::new("Import CSV")
                .key(INGEST)
                .icon(&icons::PLUS)
                .on_press_tx(State::open_analysis_import)
                .build(kit, preferences, None)
        }));
    let filters = rune::row()
        .key("data-catalog-filters")
        .w_full()
        .center_y()
        .gap(8.0)
        .flex_wrap()
        .child(
            rune::col()
                .grow(1.0)
                .min_w(156.0)
                .max_w(360.0)
                .child(name_filter(state, kit)),
        )
        .child(rune::spacer())
        .children(matches!(state.analysis.datasets, Load::Ready(_)).then(|| {
            views::quiet(views::count_label(count as u64, "imported dataset"), kit)
                .key("data-catalog-count")
        }));
    let mut catalog = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .child(toolbar)
        .child(filters)
        .child(shortcuts);

    let mut visible = 0;
    let mut datasets = rune::col()
        .key("analysis-ingested-datasets")
        .w_full()
        .gap(7.0)
        .role("list")
        .label("Imported datasets");
    for (id, dataset) in csv_datasets(state) {
        if matches_name(&dataset.title, &filter) {
            visible += 1;
            datasets = datasets.child(csv_row(id, dataset, state, preferences, kit));
        }
    }
    if count >= MAX_CSV_DATASETS {
        catalog = catalog.child(
            views::quiet(
                format!("Name filter covers the {count} loaded datasets."),
                kit,
            )
            .key("data-catalog-bound"),
        );
    }
    if state.analysis_supported() {
        if visible > 0 {
            catalog = catalog.child(section(
                "data-catalog-imported",
                "Imported datasets",
                datasets,
                kit,
            ));
        } else if filter.is_empty() && matches!(state.analysis.datasets, Load::Ready(_)) {
            catalog = catalog.child(
                views::empty_workspace(
                    &icons::DATA,
                    "No imported datasets yet",
                    if can_ingest {
                        "Select Import CSV to add a dataset."
                    } else {
                        ""
                    },
                    kit,
                )
                .key("analysis-ingested-datasets"),
            );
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
    } else {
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

    if actors {
        let collections = avatar_grid("Data collections").child(collection_card(
            actors_avatar(kit),
            "Actor records",
            preferences,
            kit,
        ));
        catalog = catalog.child(section(
            "data-collections",
            "Source collections",
            collections,
            kit,
        ));
    } else if !filter.is_empty()
        && visible == 0
        && (!state.analysis_supported() || matches!(state.analysis.datasets, Load::Ready(_)))
    {
        catalog = catalog.child(
            views::quiet("No datasets or collections match this name", kit)
                .key("data-catalog-no-match")
                .role("status"),
        );
    }

    let offset = Rc::clone(&state.data_catalog.scroll);
    rune::col()
        .key("data-catalog")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(
            views::scroll(catalog, SCROLL).on_scroll_offset(move |position| {
                offset.set(position.offset[1]);
            }),
        )
}

fn name_filter(state: &State, kit: &Kit) -> El {
    let field = TextInput::new(&state.data_catalog.filter)
        .label("Filter datasets and collections by name")
        .placeholder("Filter datasets by name")
        .leading_icon(kit.glyph.search)
        .width(None)
        .on_edit(|state: &mut State| &mut state.data_catalog.filter)
        .on_change(|_: &mut State, tx| tx.scroll_into_view(FILTER));
    let field = if state.data_catalog.filter.text.is_empty() {
        field
    } else {
        field.clear_button().on_action(|state: &mut State, tx| {
            state.data_catalog.filter.replace_text("");
            tx.scroll_into_view(FILTER);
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
    let expanded = state.data_catalog.revision_open.as_deref() == Some(id);
    let selected = id.to_owned();
    let entry = rune::col()
        .w_full()
        .padding(10.0)
        .role("listitem")
        .child(
            rune::row()
                .w_full()
                .center_y()
                .flex_wrap()
                .gap(8.0)
                .child(
                    rune::row()
                        .grow(1.0)
                        .min_w(144.0)
                        .center_y()
                        .gap(10.0)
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
                                ),
                        ),
                )
                .child(
                    ActionButton::new("Revision & schema")
                        .key(format!("analysis-dataset-{id}-schema"))
                        .on_press(move |state: &mut State| {
                            state.data_catalog.revision_open =
                                (!expanded).then(|| selected.clone());
                        })
                        .build(kit, preferences, None)
                        .expanded(expanded)
                        .description(format!("Revision and schema for {}", dataset.title)),
                )
                .child(
                    ActionButton::new("Open in Studio")
                        .key(csv_row_key(id))
                        .on_press_tx(move |state: &mut State, tx| {
                            state.open_analysis_profile(key.clone(), tx)
                        })
                        .build(kit, preferences, None)
                        .description(format!("Open {} in Studio", dataset.title)),
                ),
        )
        .children(expanded.then(|| {
            rune::col()
                .w_full()
                .pt(8.0)
                .gap(5.0)
                .child(views::quiet(format!("Revision {}", dataset.revision), kit).wrap_anywhere())
                .children(
                    dataset
                        .fields
                        .iter()
                        .map(|field| views::line(field, kit).wrap_anywhere()),
                )
        }));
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
