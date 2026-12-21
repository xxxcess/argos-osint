//! Native Actors Studio. Discovery projections and the selected dossier have separate scopes.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::search::ActorSearchHit;
use fleetworks_contracts::search::IndexState;
use rune::Cursor;
use rune::El;
use rune_kit::Kit;

use super::heading;
use super::line;
use super::quiet;
use super::task_heading;
use crate::accessibility::ViewPreferences;
use crate::app::DossierFacet;
use crate::app::Load;
use crate::app::State;
use crate::brain::ActorDossier;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components::status_pill;
use crate::ui_components::ActionButton;

mod evidence;

pub(super) fn loaded(state: &State) -> &[ActorSearchHit] {
    match &state.brain.results {
        Load::Idle => &state.actor_catalog.rows,
        Load::Ready(search) => &search.rows,
        _ => &[],
    }
}

pub(super) fn browse(preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Browse catalog")
        .key("actor-browse")
        .finish(MetalFinish::Gunmetal)
        .on_press_tx(|state: &mut State, tx| {
            state.brain.query = rune::TextEdit::new("");
            state.query_edited(tx);
            if state.actor_catalog.rows.is_empty() {
                state.load_actor_catalog();
            }
        })
        .build(kit, preferences, None)
}

fn panel(kit: &Kit) -> El {
    rune::col()
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(9.0)
        .fill(kit.c.surface_base)
}

pub(super) fn types_overview(rows: &[ActorSearchHit], kit: &Kit) -> Option<El> {
    let mut by_type = BTreeMap::<&str, usize>::new();
    let mut unknown = 0;
    for row in rows {
        if let Some(category) = nonempty(row.actor_type.as_deref()) {
            *by_type.entry(category).or_default() += 1;
        } else {
            unknown += 1;
        }
    }
    if by_type.is_empty() {
        return None;
    }

    let mut ranked: Vec<_> = by_type.into_iter().collect();
    ranked.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let other: usize = ranked.iter().skip(3).map(|(_, count)| count).sum();
    let colors = [
        StatusTone::Cyan.fg(),
        StatusTone::Info.fg(),
        StatusTone::Violet.fg(),
    ];
    let segments = ranked
        .into_iter()
        .take(3)
        .zip(colors)
        .map(|((category, count), color)| (category, count, color))
        .chain((other > 0).then_some(("Other types", other, kit.c.icon_faint)))
        .chain((unknown > 0).then_some(("Type unavailable", unknown, kit.c.border_base)));
    let mut bar = rune::row().w_full().h(6.0).radius(3.0).a11y_hidden();
    let mut legend = rune::row().gap(10.0).center_y().flex_wrap();
    for (category, count, color) in segments {
        bar = bar.child(
            rune::el()
                .grow(count as f32 / rows.len() as f32)
                .min_w(0.0)
                .h_full()
                .fill(color),
        );
        legend = legend.child(
            rune::row()
                .gap(4.0)
                .center_y()
                .child(
                    rune::el()
                        .size(6.0, 6.0)
                        .radius(3.0)
                        .fill(color)
                        .a11y_hidden(),
                )
                .child(
                    quiet(format!("{category} · {count}"), kit)
                        .max_w(130.0)
                        .wrap_anywhere(),
                ),
        );
    }
    Some(
        rune::col()
            .key("actor-type-coverage")
            .w_full()
            .gap(4.0)
            .child(quiet(format!("Actor types · {} loaded", rows.len()), kit))
            .child(bar)
            .child(legend),
    )
}

fn bars<'a>(
    title: &str,
    values: impl Iterator<Item = &'a str>,
    total: usize,
    tone: StatusTone,
    kit: &Kit,
) -> El {
    let mut counts = BTreeMap::<&str, usize>::new();
    for value in values {
        *counts.entry(value).or_default() += 1;
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let mut chart = rune::col().w_full().gap(4.0).child(heading(title, kit));
    if ranked.len() > 6 {
        chart = chart.child(quiet(format!("Top 6 of {} categories", ranked.len()), kit));
    }
    for (label, count) in ranked.into_iter().take(6) {
        chart = chart.child(
            rune::row()
                .gap(10.0)
                .center_y()
                .child(quiet(label, kit).min_w(0.0).grow(1.0).wrap_anywhere())
                .child(
                    rune::row()
                        .size(90.0, 4.0)
                        .radius(2.0)
                        .fill(kit.c.layer_03)
                        .child(
                            rune::el()
                                .h_full()
                                .radius(2.0)
                                .w_frac(count as f32 / total as f32)
                                .fill(tone.fg()),
                        )
                        .a11y_hidden(),
                )
                .child(quiet(count.to_string(), kit).w(26.0)),
        );
    }
    chart
}

pub(super) fn coverage(state: &State, kit: &Kit) -> El {
    let rows = loaded(state);
    let mut pane = rune::col().key("actor-coverage").w_full().gap(12.0);
    if rows.is_empty() {
        return pane.child(quiet(
            "Choose an actor to inspect its dossier and recorded connections.",
            kit,
        ));
    }
    let stale = match &state.brain.results {
        Load::Ready(search) => search.index.state != IndexState::Ready,
        _ => state.actor_catalog.error.is_some(),
    };
    let names = rows
        .iter()
        .map(|r| r.label.trim().to_lowercase())
        .collect::<BTreeSet<_>>();
    let ids = rows.iter().map(|r| &r.actor_id).collect::<BTreeSet<_>>();
    pane = pane
        .child(quiet(
            format!("{} unique IDs · {} unique names", ids.len(), names.len()),
            kit,
        ))
        .children(stale.then(|| quiet("Coverage may be stale", kit).role("status")))
        .child(bars(
            "Actor types",
            rows.iter().map(|row| available(row.actor_type.as_deref())),
            rows.len(),
            StatusTone::Cyan,
            kit,
        ));
    let countries = rows.iter().flat_map(|row| {
        let mut unique = row
            .countries
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>();
        if unique.is_empty() {
            unique.insert("Unavailable");
        }
        unique
    });
    pane.child(bars(
        "Countries listed",
        countries,
        rows.len(),
        StatusTone::Violet,
        kit,
    ))
    .child(quiet("Records may list multiple countries.", kit))
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn available(value: Option<&str>) -> &str {
    nonempty(value).unwrap_or("Unavailable")
}

fn columns(name: El, kind: El, countries: El) -> El {
    rune::row()
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .gap(12.0)
        .child(name.grow(1.0).min_w(0.0).wrap_anywhere())
        .child(kind.w(156.0).wrap_anywhere())
        .child(countries.w(184.0).wrap_anywhere())
}

pub(super) fn directory_header(kit: &Kit) -> El {
    // Match the row's status dot and disclosure chevron gutters.
    rune::row()
        .key("actor-directory-header")
        .w_full()
        .padding(8.0)
        .gap(8.0)
        .radius(6.0)
        .fill(kit.c.surface_base)
        .child(rune::el().w(7.0))
        .child(columns(
            quiet("Name", kit),
            quiet("Type", kit),
            quiet("Countries listed", kit),
        ))
        .child(rune::el().w(14.0))
}

pub(super) fn directory_entry(hit: &ActorSearchHit, directory: bool, kit: &Kit) -> El {
    let name = rune::text(hit.label.clone())
        .font(kit.ty.ui_medium)
        .color(kit.c.text_base);
    let kind = nonempty(hit.actor_type.as_deref());
    let countries = hit.countries.join(" · ");
    if directory {
        return columns(
            name,
            quiet(available(kind), kit),
            quiet(available(Some(&countries)), kit),
        );
    }
    let detail = [kind, nonempty(Some(&countries))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    rune::col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(name.wrap_anywhere())
        .children((!detail.is_empty()).then(|| quiet(detail, kit).wrap_anywhere()))
}

fn control(key: &str, label: &str, active: bool, kit: &Kit) -> El {
    rune::row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .checked(active)
        .focusable(true)
        .focus_ring(2.0, 0.0, kit.c.border_focus)
        .cursor(Cursor::Pointer)
        .radius(9.0)
        .px(13.0)
        .min_h(40.0)
        .center()
        .fill(if active {
            StatusTone::Cyan.bg()
        } else {
            kit.c.layer_02
        })
        .border(
            1.0,
            if active {
                StatusTone::Cyan.border()
            } else {
                kit.c.border_muted
            },
        )
        .hover(kit.c.hover)
        .press(kit.c.pressed)
        .child(
            rune::text(label.to_owned())
                .font(kit.ty.ui_medium)
                .color(if active {
                    StatusTone::Cyan.fg()
                } else {
                    kit.c.text_base
                }),
        )
}

pub(super) fn detail(
    state: &State,
    actor: &ActorDossier,
    width: f32,
    inline: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut tabs = rune::row()
        .key("actor-dossier-tabs")
        .w_full()
        .gap(8.0)
        .flex_wrap();
    for (key, label, tab) in [
        ("Dossier", "Overview", DossierFacet::Overview),
        ("Connections", "Graph", DossierFacet::Associations),
        ("Timeline", "Timeline", DossierFacet::Timeline),
        ("Brief", "Evidence", DossierFacet::Brief),
        ("Compare", "Compare", DossierFacet::Compare),
    ] {
        let button = control(
            &format!("actor-tab-{key}"),
            label,
            tab == state.brain_facet,
            kit,
        )
        .on_press(move |state: &mut State| state.brain_facet = tab);
        tabs = tabs.child(if width >= 490.0 {
            button.grow(1.0)
        } else {
            button
        });
    }
    let identity = match actor.identity_state.as_str() {
        "active" => "Active",
        value => available(Some(value)),
    };
    let badges = rune::row()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            status_pill(
                available(Some(&actor.subtype)),
                None,
                StatusTone::Violet,
                kit,
            )
            .radius(7.0),
        )
        .child(status_pill(identity, None, StatusTone::Cyan, kit).radius(7.0));
    let mut card = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(14.0)
        .child(
            rune::row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(
                    rune::col()
                        .max_w(width)
                        .min_w(0.0)
                        .grow(1.0)
                        .gap(3.0)
                        .child(task_heading(&actor.display_name, kit).key("dossier-name"))
                        .child(
                            quiet(&actor.id, kit)
                                .key("dossier-catalog-id")
                                .label(format!("Catalog ID · {}", actor.id))
                                .wrap_anywhere(),
                        ),
                )
                .child(badges),
        )
        .child(tabs);
    if actor.truncated {
        card = card.child(
            quiet(
                "Partial dossier. Some records were omitted by the server.",
                kit,
            )
            .key("actor-truncated")
            .role("status"),
        );
    }
    if !actor.gaps.is_empty() {
        card = card.child(
            quiet(format!("Coverage gaps · {}", actor.gaps.join(" · ")), kit)
                .key("actor-gaps")
                .wrap_anywhere(),
        );
    }
    let mut card = match state.brain_facet {
        DossierFacet::Overview => card.child(profile(actor, width, kit)),
        DossierFacet::Compare => card.child(compare(state, actor, width, preferences, kit)),
        _ => card.child(evidence::view(state, actor, width, preferences, kit)),
    };
    if let Some(id) = state
        .brain
        .selected_actor
        .as_ref()
        .filter(|_| inline)
        .cloned()
    {
        card = card.child(
            control("actor-tab-Catalog", "Back to catalog", false, kit).on_press_tx(
                move |state: &mut State, tx| {
                    state.toggle_actor_record(id.clone(), state.brain.highlighted);
                    let key = format!("actor-hit-{id}");
                    tx.scroll_into_view(key.clone());
                    tx.focus(key, tx.focus_visible());
                },
            ),
        );
    }
    card
}

fn attribute(label: &str, value: &str, kit: &Kit) -> El {
    rune::col()
        .gap(2.0)
        .child(quiet(label, kit).wrap_anywhere())
        .child(line(value, kit).wrap_anywhere())
}

fn profile(actor: &ActorDossier, width: f32, kit: &Kit) -> El {
    let field_row = |label: &str, value: &str| {
        let row = if width < 420.0 {
            attribute(label, value, kit)
        } else {
            rune::row()
                .min_w(0.0)
                .gap(12.0)
                .center_y()
                .child(quiet(label, kit).w_frac(0.31).wrap_anywhere())
                .child(
                    line(value, kit)
                        .font(kit.ty.body_medium)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap_anywhere(),
                )
        };
        let spacing = if width < 420.0 { 8.0 } else { 12.0 };
        rune::col()
            .w_full()
            .gap(spacing)
            .pt(spacing)
            .child(row)
            .child(
                rune::el()
                    .w_full()
                    .h(1.0)
                    .fill(kit.c.border_muted)
                    .a11y_hidden(),
            )
    };
    let mut fields = rune::col()
        .key("actor-record-fields")
        .w_full()
        .child(field_row(
            "Aliases",
            available(Some(&actor.aliases.join(" · "))),
        ));
    for (key, label) in [
        ("country_of_origin", "Country of origin"),
        ("countries_operated_in", "Operating countries"),
    ] {
        let value = actor
            .metadata
            .iter()
            .find(|field| field.key == key)
            .and_then(|field| field.value.as_deref());
        fields = fields.child(field_row(label, available(value)));
    }
    for field in &actor.metadata {
        if !matches!(
            field.key.as_str(),
            "country_of_origin" | "countries_operated_in"
        ) {
            fields = fields.child(field_row(
                &field.key.replace('_', " "),
                available(field.value.as_deref()),
            ));
        }
    }
    rune::col()
        .w_full()
        .gap(14.0)
        .child(fields.child(field_row(
            "Catalog source",
            available(actor.catalog_source_id.as_deref()),
        )))
        .child(
            rune::col()
                .key("actor-related-evidence")
                .w_full()
                .gap(8.0)
                .pt(12.0)
                .child(
                    rune::text("Related evidence")
                        .role("heading")
                        .font(kit.ty.small_medium)
                        .color(kit.c.text_muted),
                )
                .child(evidence::summary(actor, true, kit)),
        )
        .children(
            nonempty(actor.description.as_deref())
                .map(|description| attribute("Description", description, kit)),
        )
}

fn projected(row: &ActorSearchHit, kit: &Kit) -> El {
    panel(kit)
        .child(heading(&row.label, kit).wrap_anywhere())
        .child(attribute("Canonical ID", &row.actor_id, kit))
        .child(attribute("Type", available(row.actor_type.as_deref()), kit))
        .child(attribute(
            "Countries listed",
            available(Some(&row.countries.join(" · "))),
            kit,
        ))
        .child(attribute(
            "Matched alias",
            available(row.matched_alias.as_deref()),
            kit,
        ))
        .child(attribute(
            "Description",
            available(row.summary.as_deref()),
            kit,
        ))
        .child(quiet(
            format!("Projection revision {}", row.projection_revision),
            kit,
        ))
}

fn compare(
    state: &State,
    actor: &ActorDossier,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let rows = loaded(state);
    let Some(left) = rows.iter().find(|row| row.actor_id == actor.id) else {
        return quiet(
            "This canonical ID is outside the loaded results. Refresh the catalog to compare.",
            kit,
        );
    };
    let others = rows
        .iter()
        .filter(|row| row.actor_id != actor.id)
        .collect::<Vec<_>>();
    if others.is_empty() {
        return quiet(
            "Load another actor or broaden your search to compare distinct IDs.",
            kit,
        );
    }
    let index = others
        .iter()
        .position(|row| state.brain.studio.compare.as_ref() == Some(&row.actor_id))
        .or_else(|| {
            others
                .iter()
                .position(|row| row.label.eq_ignore_ascii_case(&left.label))
        })
        .unwrap_or(0);
    let mut header = rune::row().gap(8.0).center_y().flex_wrap().child(
        heading(
            format!("Compare with {} of {}", index + 1, others.len()),
            kit,
        )
        .grow(1.0),
    );
    if others.len() > 1 {
        for (label, target) in [
            ("Previous", (index + others.len() - 1) % others.len()),
            ("Next", (index + 1) % others.len()),
        ] {
            let id = others[target].actor_id.clone();
            header = header.child(
                ActionButton::new(label)
                    .key(format!("actor-compare-{label}"))
                    .finish(MetalFinish::Gunmetal)
                    .on_press(move |state: &mut State| {
                        state.brain.studio.compare = Some(id.clone())
                    })
                    .build(kit, preferences, None),
            );
        }
    }
    let mut pair = if width >= 492.0 {
        rune::row()
    } else {
        rune::col()
    }
    .gap(10.0)
    .w_full();
    for row in [left, others[index]] {
        let mut column = rune::col().min_w(0.0);
        if width >= 492.0 {
            column = column.w_frac(0.48);
        }
        pair = pair.child(column.child(projected(row, kit)));
    }
    rune::col().key("actor-comparison").gap(10.0)
        .child(header)
        .child(quiet("Loaded projections only. Matching names or countries do not establish a shared identity.", kit))
        .child(pair)
}
