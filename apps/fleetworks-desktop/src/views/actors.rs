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
        .fill(kit.c.layer_02)
        .border(1.0, kit.c.border_base)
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
    let mut chart = panel(kit).child(heading(title, kit));
    if ranked.len() > 6 {
        chart = chart.child(quiet(format!("Top 6 of {} categories", ranked.len()), kit));
    }
    for (label, count) in ranked.into_iter().take(6) {
        chart = chart
            .child(
                rune::row()
                    .gap(10.0)
                    .center_y()
                    .child(line(label, kit).min_w(0.0).grow(1.0))
                    .child(heading(count.to_string(), kit)),
            )
            .child(
                rune::row()
                    .h(5.0)
                    .radius(3.0)
                    .w_full()
                    .fill(kit.c.border_base)
                    .child(
                        rune::row()
                            .h(5.0)
                            .radius(3.0)
                            .w_frac(count as f32 / total as f32)
                            .fill(tone.fg()),
                    ),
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
    let (scope, stale) = match &state.brain.results {
        Load::Ready(search) => ("Search results", search.index.state != IndexState::Ready),
        _ => ("Catalog", state.actor_catalog.error.is_some()),
    };
    let names = rows
        .iter()
        .map(|r| r.label.trim().to_lowercase())
        .collect::<BTreeSet<_>>();
    let ids = rows.iter().map(|r| &r.actor_id).collect::<BTreeSet<_>>();
    let mut head = rune::row()
        .center_y()
        .flex_wrap()
        .gap(8.0)
        .child(heading(format!("{scope} · loaded coverage"), kit).role("heading"))
        .child(status_pill(
            format!("{} IDs", ids.len()),
            None,
            StatusTone::Cyan,
            kit,
        ))
        .child(status_pill(
            format!("{} names", names.len()),
            None,
            StatusTone::Violet,
            kit,
        ));
    if stale {
        head = head.child(status_pill("May be stale", None, StatusTone::Warn, kit));
    }
    pane = pane.child(head)
        .child(quiet(format!("Based on {} loaded records. Select a record to explore its dossier or compare IDs.", rows.len()), kit))
        .child(bars("Actor types", rows.iter().map(|row| available(row.actor_type.as_deref())), rows.len(), StatusTone::Cyan, kit));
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
    .child(quiet(
        "A projection can list multiple countries. Check the dossier for origin and operations.",
        kit,
    ))
}

fn available(value: Option<&str>) -> &str {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("Unavailable")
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
        .radius(7.0)
        .px(10.0)
        .py(8.0)
        .center_y()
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
                kit.c.border_base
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
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut tabs = rune::row().gap(6.0).flex_wrap();
    if let Some(id) = state.brain.selected_actor.clone() {
        tabs = tabs.child(
            control("actor-tab-Catalog", "Catalog", false, kit).on_press_tx(
                move |state: &mut State, tx| {
                    state.toggle_actor_record(id.clone(), state.brain.highlighted);
                    let key = format!("actor-hit-{id}");
                    tx.scroll_into_view(key.clone());
                    tx.focus(key, tx.focus_visible());
                },
            ),
        );
    }
    for (key, label, tab) in [
        ("Dossier", "Overview", DossierFacet::Overview),
        ("Connections", "Graph", DossierFacet::Associations),
        ("Timeline", "Timeline", DossierFacet::Timeline),
        ("Brief", "Evidence", DossierFacet::Brief),
        ("Compare", "Compare", DossierFacet::Compare),
    ] {
        tabs = tabs.child(
            control(
                &format!("actor-tab-{key}"),
                label,
                tab == state.brain_facet,
                kit,
            )
            .on_press(move |state: &mut State| state.brain_facet = tab),
        );
    }
    let mut card = rune::col()
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .center_y()
                .child(
                    heading(&actor.display_name, kit)
                        .key("dossier-name")
                        .max_w(width)
                        .wrap_anywhere(),
                )
                .child(status_pill(&actor.subtype, None, StatusTone::Violet, kit))
                .child(status_pill(
                    &actor.identity_state,
                    None,
                    StatusTone::Cyan,
                    kit,
                )),
        )
        .child(quiet(&actor.id, kit).wrap_anywhere())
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
    match state.brain_facet {
        DossierFacet::Overview => card.child(profile(actor, kit)),
        DossierFacet::Compare => card.child(compare(state, actor, width, preferences, kit)),
        _ => card.child(evidence::view(state, actor, width, preferences, kit)),
    }
}

fn attribute(label: &str, value: &str, kit: &Kit) -> El {
    rune::col()
        .gap(2.0)
        .child(quiet(label, kit).wrap_anywhere())
        .child(line(value, kit).wrap_anywhere())
}

fn profile(actor: &ActorDossier, kit: &Kit) -> El {
    let mut body = rune::col()
        .gap(10.0)
        .child(line(available(actor.description.as_deref()), kit).wrap_anywhere())
        .child(evidence::counts(actor, kit))
        .child(attribute(
            "Aliases",
            available(Some(&actor.aliases.join(" · "))),
            kit,
        ));
    let mut fields = panel(kit).child(heading("Geography and sources", kit));
    for (key, label) in [
        ("country_of_origin", "Country of origin"),
        ("countries_operated_in", "Operating countries"),
    ] {
        let value = actor
            .metadata
            .iter()
            .find(|field| field.key == key)
            .and_then(|field| field.value.as_deref());
        fields = fields.child(attribute(label, available(value), kit));
    }
    for field in &actor.metadata {
        if !matches!(
            field.key.as_str(),
            "country_of_origin" | "countries_operated_in"
        ) {
            fields = fields.child(attribute(
                &field.key.replace('_', " "),
                available(field.value.as_deref()),
                kit,
            ));
        }
    }
    body = body.child(fields);
    body.child(attribute(
        "Catalog source ID",
        available(actor.catalog_source_id.as_deref()),
        kit,
    ))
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
