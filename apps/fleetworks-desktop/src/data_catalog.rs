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
    pub(crate) analysis_opener: Option<CatalogOpener>,
    pub(crate) refresh_error: Option<String>,
}

impl Default for DataCatalog {
    fn default() -> Self {
        Self {
            filter: TextEdit::new(""),
            scroll: Rc::default(),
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
            && (!self.analysis_supported() || self.analysis.data.is_none())
    }

    pub(crate) fn restore_data_catalog(&self, opener: Option<&CatalogOpener>, tx: &mut Tx) {
        let filter = self.data_catalog.filter.text.trim().to_lowercase();
        let focus = match opener {
            Some(CatalogOpener::Ingest) if self.analysis_can_import() => Some(INGEST.to_owned()),
            Some(CatalogOpener::Dataset(DatasetKey::Actors)) if matches_name("Actors", &filter) => {
                Some(ACTOR_CATALOG_TRIGGER.to_owned())
            }
            Some(CatalogOpener::Dataset(DatasetKey::Bbk { .. }))
                if self.apps_supported() && matches_name("BBK", &filter) =>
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
    let filter = state.data_catalog.filter.text.trim().to_lowercase();
    let actors = matches_name("Actors", &filter);
    let bbk = state.apps_supported() && matches_name("BBK", &filter);
    let watch = state.watch_supported() && matches_vigil(&filter);
    let can_ingest = state.analysis_can_import();
    let mut catalog = rune::col().w_full();

    if actors || bbk || watch {
        catalog = catalog.child(section(
            "data-collections",
            "Collections",
            avatar_grid("Data collections")
                .children(actors.then(|| actors_avatar(kit)))
                .children(bbk.then(|| crate::bbk_timeline::collection_avatar(kit)))
                .children(watch.then(|| crate::watch::collection(kit))),
            kit,
        ));
    }

    let mut count = 0;
    let mut visible = 0;
    let mut datasets = rune::col()
        .w_full()
        .gap(4.0)
        .role("list")
        .label("Ingested datasets");
    for (id, dataset) in csv_datasets(state) {
        count += 1;
        if matches_name(&dataset.title, &filter) {
            visible += 1;
            datasets = datasets.child(csv_row(id, dataset, kit));
        }
    }

    if state.analysis_supported() {
        if visible > 0 {
            catalog = catalog.child(section(
                "analysis-ingested-datasets",
                "Ingested datasets",
                datasets,
                kit,
            ));
        } else if filter.is_empty() {
            let contents = match &state.analysis.datasets {
                Load::Ready(_) => rune::col()
                    .gap(4.0)
                    .child(views::quiet("No ingested datasets yet", kit))
                    .children(
                        can_ingest
                            .then(|| views::quiet("Select Ingest CSV to add a dataset.", kit)),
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
        && (!state.analysis_supported() || matches!(state.analysis.datasets, Load::Ready(_)))
    {
        catalog = catalog.child(
            views::quiet("No datasets match this name", kit)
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
                                .child(views::heading("Datasets", kit).role("heading"))
                                .child(rune::spacer())
                                .child(
                                    rune::col()
                                        .grow(1.0)
                                        .min_w(156.0)
                                        .max_w(300.0)
                                        .child(name_filter(state, kit)),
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

fn name_filter(state: &State, kit: &Kit) -> El {
    let field = TextInput::new(&state.data_catalog.filter)
        .label("Filter datasets by name")
        .placeholder("Filter datasets")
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

fn loading(kit: &Kit) -> El {
    views::quiet("Loading datasets…", kit)
        .key("analysis-datasets-loading")
        .role("status")
}

fn actors_avatar(kit: &Kit) -> El {
    avatar(ACTOR_CATALOG_TRIGGER, "Actors", &icons::BRAIN, 86.0, kit)
        .on_press_tx(State::open_actor_catalog)
}

fn csv_row(id: &str, dataset: &DatasetRef, kit: &Kit) -> El {
    let key = dataset.key.clone();
    // Only show metadata for this exact catalog entry. A previously opened
    // run may belong to an older revision, or to another dataset entirely.
    let rows = dataset.row_count.map_or_else(
        || "Rows unknown".to_owned(),
        |count| views::count_label(count, "row"),
    );
    let fields = views::count_label(dataset.fields.len() as u64, "field");
    rune::row()
        .key(csv_row_key(id))
        .role("button")
        .label(dataset.title.clone())
        .description(format!("{rows}, {fields}. Open Studio"))
        .help(dataset.title.clone())
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .w_full()
        .center_y()
        .padding(12.0)
        .gap(12.0)
        .radius(8.0)
        .fill(kit.c.layer_01)
        .hover(kit.c.layer_02)
        .child(
            rune::icon(&icons::PAPERCLIP, 16.0)
                .color(StatusTone::Accent.fg())
                .a11y_hidden(),
        )
        .child(
            views::heading(&dataset.title, kit)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        )
        .child(views::quiet(rows, kit).a11y_hidden())
        .child(views::quiet(fields, kit).a11y_hidden())
        .child(
            rune::icon(&icons::CHEVRON_RIGHT, 14.0)
                .color(kit.c.text_muted)
                .a11y_hidden(),
        )
        .on_press_tx(move |state: &mut State, tx| state.open_analysis_profile(key.clone(), tx))
}

pub(crate) fn avatar(
    key: impl Into<String>,
    title: &str,
    icon: &'static Icon,
    width: f32,
    kit: &Kit,
) -> El {
    rune::col()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .items_center()
        .w(width)
        .gap(6.0)
        .padding(6.0)
        .radius(8.0)
        .hover(kit.c.layer_02)
        .child(
            rune::row()
                .size(46.0, 46.0)
                .radius(23.0)
                .center()
                .fill(kit.c.layer_01)
                .border(1.0, StatusTone::Accent.border())
                .child(
                    rune::icon(icon, 20.0)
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
