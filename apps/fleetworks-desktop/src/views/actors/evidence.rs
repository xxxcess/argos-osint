//! First-degree records from the authorized dossier. Keep the source index across view changes.

use chrono::DateTime;
use chrono::FixedOffset;
use rune::Cursor;
use rune::El;
use rune::LineCap;
use rune::Shape;
use rune_kit::Kit;

use super::available;
use super::control;
use super::heading;
use super::line;
use super::panel;
use super::quiet;
use crate::accessibility::ViewPreferences;
use crate::app::DossierFacet;
use crate::app::State;
use crate::brain::ActorDossier;
use crate::brain::Association;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components::status_pill;
use crate::ui_components::ActionButton;

const PAGE: usize = 6;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Claim,
    Mention,
    Inference,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Claim => "Claim",
            Self::Mention => "Brief mention",
            Self::Inference => "Inference",
        }
    }
    fn meaning(self) -> &'static str {
        match self {
            Self::Claim => "An assertion about this actor. Check the source before relying on it.",
            Self::Mention => {
                "The brief mentions this actor. A mention alone does not establish involvement."
            }
            Self::Inference => {
                "A possible implication. Look for independent evidence before drawing a conclusion."
            }
        }
    }
    fn tone(self) -> StatusTone {
        match self {
            Self::Claim => StatusTone::Cyan,
            Self::Mention => StatusTone::Violet,
            Self::Inference => StatusTone::Warn,
        }
    }
}

struct Record<'a> {
    index: usize,
    kind: Kind,
    link: &'a Association,
    date: Option<DateTime<FixedOffset>>,
}

fn records(actor: &ActorDossier) -> Vec<Record<'_>> {
    [
        (Kind::Claim, &actor.claims),
        (Kind::Mention, &actor.briefs),
        (Kind::Inference, &actor.inferences),
    ]
    .into_iter()
    .flat_map(|(kind, links)| links.iter().map(move |link| (kind, link)))
    .enumerate()
    .map(|(index, (kind, link))| Record {
        index,
        kind,
        link,
        date: link
            .recorded_at
            .as_deref()
            .and_then(|date| DateTime::parse_from_rfc3339(date).ok()),
    })
    .collect()
}

pub(super) fn summary(actor: &ActorDossier, overview: bool, kit: &Kit) -> El {
    let groups = [
        ("claims", "claim", actor.claims.len(), Kind::Claim),
        (
            "mentions",
            "brief mention",
            actor.briefs.len(),
            Kind::Mention,
        ),
        (
            "inferences",
            "inference",
            actor.inferences.len(),
            Kind::Inference,
        ),
    ];
    let counts = groups.map(|(_, noun, count, _)| crate::views::count_label(count as u64, noun));
    let detail = quiet(counts.join(" · "), kit).key("actor-evidence-counts");
    let summary = rune::col().w_full().min_w(0.0).gap(6.0);
    if groups.iter().all(|(_, _, count, _)| *count == 0) {
        return summary.child(detail);
    }
    let mix = groups.map(
        |(key, noun, count, kind)| crate::visual_primitives::Segment::<State> {
            key,
            label: noun,
            count: count as u64,
            color: if overview && kind == Kind::Claim {
                StatusTone::Info.fg()
            } else {
                kind.tone().fg()
            },
            activate: None,
        },
    );
    let bar = crate::visual_primitives::proportional_bar(
        "actor-evidence-mix",
        "Loaded evidence entries",
        &mix,
        kit,
    )
    .h(if overview { 13.0 } else { 6.0 })
    .description(counts.join(", "))
    .clip_rounded(4.0);
    if overview {
        summary.child(bar).child(detail)
    } else {
        summary.child(detail).child(bar)
    }
}

pub(super) fn view(
    state: &State,
    actor: &ActorDossier,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut rows = records(actor);
    let timeline = state.brain_facet == DossierFacet::Timeline;
    let brief = state.brain_facet == DossierFacet::Brief;
    let mut body = rune::col().w_full().gap(10.0);
    if brief {
        body = body
            .child(heading("Brief preview · loaded dossier only", kit).key("actor-brief"))
            .child(line(available(actor.description.as_deref()), kit).wrap_anywhere())
            .child(
                quiet(
                    format!(
                        "Catalog source · {}  /  Unpublished",
                        available(actor.catalog_source_id.as_deref())
                    ),
                    kit,
                )
                .wrap_anywhere(),
            );
    }
    body = body.child(summary(actor, false, kit));
    if rows.is_empty() {
        return body.child(
            quiet("No recorded connections in this dossier. Check the source and coverage in Overview.", kit)
                .key("actor-links-empty"),
        );
    }
    if timeline {
        rows.sort_by_key(|row| std::cmp::Reverse(row.date));
    }
    let selection = &state.brain.studio;
    let position = rows
        .iter()
        .position(|row| Some(row.index) == selection.evidence)
        .unwrap_or(0);
    let inspection_open = selection.evidence == Some(rows[position].index);
    let selected = &rows[position];
    let start = position / PAGE * PAGE;
    let end = (start + PAGE).min(rows.len());
    let can_show_map = !timeline && !brief && width >= 390.0;
    let show_map = can_show_map && !selection.list;
    let mut controls = rune::row().gap(6.0).flex_wrap().center_y();
    if timeline {
        controls = controls.child(quiet("Newest recorded first · undated records follow", kit));
    }
    let view_switch = || {
        let (key, label, next) = if show_map {
            ("actor-links-List", "View as list", "actor-links-Map")
        } else {
            ("actor-links-Map", "View as graph", "actor-links-List")
        };
        control(key, label, false, kit).on_press_tx(move |state: &mut State, tx| {
            state.brain.studio.list = show_map;
            tx.scroll_into_view(next);
            tx.focus(next, tx.focus_visible());
        })
    };
    if can_show_map && !show_map {
        controls = controls.child(view_switch());
    }
    if rows.len() > PAGE {
        controls = controls
            .child(quiet(format!("{}–{} of {}", start + 1, end, rows.len()), kit).grow(1.0));
        for (label, target) in [
            ("Previous", start.checked_sub(PAGE)),
            ("Next", (end < rows.len()).then_some(end)),
        ] {
            let next = target.map(|i| rows[i].index);
            controls = controls.child(
                ActionButton::new(label)
                    .key(format!("actor-links-{label}"))
                    .finish(MetalFinish::Gunmetal)
                    .disabled(next.is_none())
                    .on_press(move |state: &mut State| state.brain.studio.evidence = next)
                    .build(kit, preferences, None),
            );
        }
    }
    body = body
        .children((timeline || rows.len() > PAGE || can_show_map && !show_map).then_some(controls));
    let page = &rows[start..end];
    if show_map {
        let selected_index = inspection_open.then_some(selected.index);
        return body
            .child(map(actor, page, selected_index, width, kit))
            .child(
                rune::row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(
                        quiet("Each entry retains its evidence type and source.", kit)
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(view_switch()),
            )
            .children(inspection_open.then(|| inspector(selected, timeline, preferences, kit)));
    }
    let mut undated = false;
    for row in page {
        if timeline && !undated && row.date.is_none() {
            undated = true;
            body = body.child(heading("Undated or invalid date", kit).key("actor-undated"));
        }
        let active = inspection_open && row.index == selected.index;
        let mut tile = button(row, active, kit)
            .w_full()
            .padding(10.0)
            .gap(5.0)
            .child(
                rune::row()
                    .gap(8.0)
                    .flex_wrap()
                    .center_y()
                    .child(
                        rune::text(row.kind.label())
                            .font(kit.ty.ui_medium)
                            .color(row.kind.tone().fg()),
                    )
                    .child(
                        rune::text(date_label(row))
                            .font(kit.ty.small)
                            .color(kit.c.text_muted),
                    ),
            )
            .child(
                rune::text(&row.link.node.label)
                    .font(kit.ty.body)
                    .color(kit.c.text_base)
                    .wrap_anywhere(),
            );
        if brief {
            tile = tile.child(
                rune::text(format!(
                    "{} · {}",
                    row.link.node.id, row.link.relationship.id
                ))
                .font(kit.ty.small)
                .color(kit.c.text_muted)
                .wrap_anywhere(),
            );
        }
        body = body.child(tile);
        if active {
            body = body.child(inspector(row, timeline, preferences, kit));
        }
    }
    body
}

fn date_label(row: &Record<'_>) -> String {
    row.date
        .map(|date| date.to_rfc3339())
        .unwrap_or_else(|| "Date unavailable".into())
}

fn inspector(row: &Record<'_>, timeline: bool, preferences: ViewPreferences, kit: &Kit) -> El {
    let link = row.link;
    let index = row.index;
    let (label, facet) = if timeline {
        ("Show in connections", DossierFacet::Associations)
    } else {
        ("Show in timeline", DossierFacet::Timeline)
    };
    panel(kit)
        .key("actor-inspector")
        .child(
            rune::row()
                .gap(6.0)
                .flex_wrap()
                .center_y()
                .child(status_pill(row.kind.label(), None, row.kind.tone(), kit))
                .child(
                    heading(&link.node.label, kit)
                        .min_w(0.0)
                        .grow(1.0)
                        .wrap_anywhere(),
                ),
        )
        .child(line(row.kind.meaning(), kit))
        .child(
            quiet(
                format!(
                    "{} · {}  /  Recorded · {}",
                    link.relationship.label,
                    link.relationship.id,
                    date_label(row)
                ),
                kit,
            )
            .wrap_anywhere(),
        )
        .child(
            quiet(
                format!(
                    "Record ID · {}  /  Revision · {}",
                    link.node.id,
                    available(Some(&link.node.revision))
                ),
                kit,
            )
            .wrap_anywhere(),
        )
        .child(
            ActionButton::new(label)
                .key("actor-evidence-switch")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(move |state: &mut State, tx| {
                    state.brain.studio.evidence = Some(index);
                    state.brain_facet = facet;
                    let key = format!("actor-evidence-{index}");
                    tx.scroll_into_view(key.clone());
                    tx.focus(key, tx.focus_visible());
                })
                .build(kit, preferences, None),
        )
}

fn button(row: &Record<'_>, active: bool, kit: &Kit) -> El {
    let tone = row.kind.tone();
    let index = row.index;
    rune::col()
        .key(format!("actor-evidence-{index}"))
        .role("button")
        .label(format!(
            "{} · {} · {} · {}",
            row.kind.label(),
            row.link.node.label,
            row.link.relationship.id,
            date_label(row)
        ))
        .checked(active)
        .focusable(true)
        .focus_ring(2.0, 1.0, kit.c.border_focus)
        .cursor(Cursor::Pointer)
        .radius(7.0)
        .fill(if active { tone.bg() } else { kit.c.layer_02 })
        .border(if active { 2.0 } else { 1.0 }, tone.border())
        .hover(kit.c.hover)
        .press(kit.c.pressed)
        .on_press(move |state: &mut State| state.brain.studio.evidence = Some(index))
}

fn map(
    actor: &ActorDossier,
    rows: &[Record<'_>],
    selected: Option<usize>,
    width: f32,
    kit: &Kit,
) -> El {
    let node_width = (width * 0.27).min(176.0);
    let bands = rows.len().div_ceil(2);
    let height = (bands as f32 * 78.0).max(126.0);
    let center = [width / 2.0, height / 2.0];
    let mut shape = Shape::new();
    let mut nodes = Vec::new();
    for (slot, row) in rows.iter().enumerate() {
        let left = slot % 2 == 0;
        let side_count = if left { bands } else { rows.len() / 2 };
        let x = if left { 0.0 } else { width - node_width };
        let y = height * (0.5 + (slot / 2) as f32) / side_count as f32;
        let active = Some(row.index) == selected;
        let ink = row.kind.tone().fg();
        let wire = ink.alpha(if active { 1.0 } else { 0.72 });
        let line_width = if active { 2.5 } else { 1.5 };
        let at = |fraction: f32| {
            [
                center[0] + (x + node_width / 2.0 - center[0]) * fraction,
                center[1] + (y - center[1]) * fraction,
            ]
        };
        if row.kind == Kind::Inference {
            let steps = (width / 36.0).ceil() as usize;
            for step in 0..steps {
                shape = shape.line(
                    at(step as f32 / steps as f32),
                    at((step as f32 + 0.55) / steps as f32),
                    line_width,
                    LineCap::Butt,
                    wire,
                );
            }
        } else {
            shape = shape.line(center, at(1.0), line_width, LineCap::Butt, wire);
        }
        nodes.push(
            button(row, active, kit)
                .size(node_width, 60.0)
                .absolute(x, y - 30.0)
                .px(7.0)
                .gap(2.0)
                .radius(10.0)
                .border(if active { 2.0 } else { 1.0 }, wire)
                .center()
                .child(rune::text(row.kind.label()).font(kit.ty.small).color(ink))
                .child(
                    rune::text(&row.link.node.label)
                        .w_full()
                        .align(rune::Align::Center)
                        .font(kit.ty.ui_medium)
                        .color(kit.c.text_base)
                        .truncate(),
                ),
        );
    }
    rune::row()
        .key("actor-map")
        .size(width, height)
        .child(
            rune::canvas(shape)
                .size(width, height)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        )
        .child(
            rune::col()
                .size(node_width, 62.0)
                .absolute(center[0] - node_width / 2.0, center[1] - 31.0)
                .px(7.0)
                .gap(2.0)
                .center()
                .radius(10.0)
                .fill(kit.c.bg_deep)
                .border(1.5, kit.c.border_focus)
                .child(
                    rune::text("Actor")
                        .font(kit.ty.small)
                        .color(kit.c.text_muted),
                )
                .child(
                    rune::text(&actor.display_name)
                        .w_full()
                        .align(rune::Align::Center)
                        .font(kit.ty.ui_medium)
                        .color(kit.c.text_base)
                        .truncate(),
                ),
        )
        .children(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Load;
    use rune::Env;
    use rune::Runtime;

    fn dossier() -> ActorDossier {
        serde_json::from_value(serde_json::json!({
            "id":"first", "display_name":"Harbor Union", "subtype":"Organization",
            "identity_state":"active", "aliases":[], "metadata":[],
            "claims":[
                {"node":{"id":"one","label":"Lease","revision":"v1"},
                 "relationship":{"id":"r1","label":"concerns"},
                 "recorded_at":"2026-01-02T02:00:00+05:00"},
                {"node":{"id":"two","label":"Lease"},
                 "relationship":{"id":"r2","label":"concerns"},
                 "recorded_at":"2026-01-01T23:00:00Z"}
            ],
            "briefs":[{"node":{"id":"three","label":"Mention"},
                "relationship":{"id":"r3","label":"mentioned_in"},"recorded_at":"unknown"}],
            "inferences":[{"node":{"id":"four","label":"Capacity"},
                "relationship":{"id":"r4","label":"concerns"}}],
            "gaps":["Missing source"], "truncated":true
        }))
        .unwrap()
    }

    #[test]
    fn timeline_uses_instants_and_keeps_unknown_dates_out_of_the_chronology() {
        let actor = dossier();
        let mut links = records(&actor);
        links.sort_by_key(|row| std::cmp::Reverse(row.date));
        assert_eq!(
            links
                .iter()
                .map(|r| r.link.relationship.id.as_str())
                .collect::<Vec<_>>(),
            ["r2", "r1", "r3", "r4"]
        );
        assert!(links[2..].iter().all(|row| row.date.is_none()));
        assert_eq!(links[1].link.node.revision, "v1");
        assert_eq!(links[1].index, 0);
    }

    #[test]
    fn actor_switch_and_late_reply_cannot_reuse_a_previous_evidence_selection() {
        let mut state = crate::tests::registered_fixture();
        state.fixture_show_actor_search();
        state.brain.results = Load::Ready(crate::tests::brain_search_response_fixture());
        state.toggle_actor(0);
        let first = state.brain.detail_revision;
        state.brain.complete_dossier(first, Ok(dossier()));
        state.brain.studio.evidence = Some(3);
        state.brain.studio.compare = Some("second".into());
        state.toggle_actor(1);
        let mut second = dossier();
        second.id = "second".into();
        second.inferences.clear();
        state
            .brain
            .complete_dossier(state.brain.detail_revision, Ok(second));
        assert!(state.brain.studio.evidence.is_none());
        assert!(state.brain.studio.compare.is_none());
        state.brain.studio.evidence = Some(1);
        state.brain.complete_dossier(first, Ok(dossier()));
        assert_eq!(state.brain.studio.evidence, Some(1));
        assert!(matches!(state.brain.dossier,Load::Ready(actor) if actor.id == "second"));
    }

    #[test]
    fn long_actor_evidence_text_stays_inside_the_dossier_and_map_tiles() {
        let name = "WW".repeat(52);
        let evidence = "MM".repeat(52);
        let record_id = "0123456789ABCDEF".repeat(8);
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.fixture_show_actor_search();
            state.brain.results = Load::Ready(crate::tests::brain_search_response_fixture());
            state.toggle_actor(0);
            let mut actor = dossier();
            actor.display_name.clone_from(&name);
            actor.claims[0].node.label.clone_from(&evidence);
            actor.claims[0].node.id.clone_from(&record_id);
            state
                .brain
                .complete_dossier(state.brain.detail_revision, Ok(actor));
            state.brain_facet = DossierFacet::Associations;
            let mut runtime = Runtime::new(
                state,
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);
            runtime.frame(0.25);
            assert!(runtime.find("actor-inspector").is_none());
            let elements = runtime.elements();
            let panel = |key: &str| {
                elements
                    .iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key} at {size:?}"))
            };
            let contained = |content: &[f32; 4], bounds: &[f32; 4]| {
                content[0] >= bounds[0] && content[0] + content[2] <= bounds[0] + bounds[2]
            };
            let title = panel("dossier-name");
            assert_eq!(title.text.as_deref(), Some(name.as_str()));
            assert!(contained(&title.rect, &panel("actor-dossier").rect));
            assert!(title.rect[3] > 24.0, "the complete title wraps at {size:?}");
            let tile = panel("actor-evidence-0");
            let tile_text = elements
                .iter()
                .find(|element| {
                    element.text.as_deref() == Some(evidence.as_str())
                        && element.path.starts_with(&tile.path)
                })
                .expect("the map tile retains the full evidence label");
            assert!(contained(&tile_text.rect, &tile.rect));

            runtime.update(|_, tx| tx.scroll_into_view("actor-evidence-0"));
            runtime.frame(0.35);
            let (x, y) = runtime
                .find("actor-evidence-0")
                .expect("inspectable record");
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.45);
            assert_eq!(runtime.state.brain.studio.evidence, Some(0));

            let inspected = runtime.elements();
            let inspector = inspected
                .iter()
                .find(|element| element.key.as_deref() == Some("actor-inspector"))
                .expect("activation opens the actor inspector");
            let record_text = inspected
                .iter()
                .find(|element| {
                    element.text.as_deref().is_some_and(|text| {
                        text.starts_with("Record ID · ") && text.contains(&record_id)
                    })
                })
                .expect("the inspector preserves the full linked record ID");
            assert!(contained(&record_text.rect, &inspector.rect));
            assert!(
                record_text.rect[3] > 24.0,
                "the linked record ID wraps at {size:?}"
            );
        }
    }

    #[test]
    fn directory_shows_projected_countries_without_loading_a_dossier() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.fixture_show_actor_search();
            let mut search = crate::tests::brain_search_response_fixture();
            search.index.state = fleetworks_contracts::search::IndexState::Ready;
            search.rows[0].countries = vec!["Canada".into(), "Ireland".into()];
            state.brain.results = Load::Ready(search);
            state.intents.clear();
            let mut runtime = Runtime::new(
                state,
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.reduced_motion = true;
            runtime.frame(0.0);
            assert_eq!(
                runtime.find("actor-directory-header").is_some(),
                size.0 > 810.0
            );
            assert!(runtime.elements().iter().any(|element| element
                .text
                .as_deref()
                .is_some_and(|text| text.contains("Canada · Ireland"))));
            assert!(runtime.state.intents.is_empty());
        }
    }

    #[test]
    fn production_map_list_timeline_and_comparison_keep_canonical_scope() {
        let mut state = crate::tests::registered_fixture();
        state.fixture_show_actor_search();
        let mut search = crate::tests::brain_search_response_fixture();
        search.index.state = fleetworks_contracts::search::IndexState::Ready;
        for row in &mut search.rows {
            row.label = "Harbor Union".into();
        }
        state.brain.results = Load::Ready(search);
        state.toggle_actor(0);
        state
            .brain
            .complete_dossier(state.brain.detail_revision, Ok(dossier()));
        state.intents.clear();
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (1500.0, 1080.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        runtime.frame(0.0);
        runtime.frame(0.02);
        let mut clock = 0.02;
        let mut click = |runtime: &mut Runtime<State>, key: &str| {
            runtime.update(|_, tx| tx.scroll_into_view(key));
            clock += 0.02;
            runtime.frame(clock);
            let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("missing {key}"));
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            clock += 0.02;
            runtime.frame(clock);
        };
        click(&mut runtime, "actor-tab-Connections");
        assert!(runtime.find("actor-map").is_some());
        assert!(runtime.find("actor-evidence-mix").is_some());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("actor-evidence-counts")
                && element.text.as_deref() == Some("2 claims · 1 brief mention · 1 inference")
        }));
        assert!(runtime.find("actor-truncated").is_some());
        assert!(runtime.find("actor-gaps").is_some());
        click(&mut runtime, "actor-evidence-3");
        assert_eq!(runtime.state.brain.studio.evidence, Some(3));
        click(&mut runtime, "actor-links-List");
        assert!(runtime.find("actor-map").is_none());
        assert_eq!(runtime.state.brain.studio.evidence, Some(3));
        click(&mut runtime, "actor-links-Map");
        assert!(runtime.find("actor-map").is_some());
        assert_eq!(runtime.state.brain.studio.evidence, Some(3));
        click(&mut runtime, "actor-evidence-switch");
        assert_eq!(runtime.state.brain_facet, DossierFacet::Timeline);
        assert_eq!(runtime.state.brain.studio.evidence, Some(3));
        assert!(runtime
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("actor-evidence-3") && element.focused));
        assert!(runtime.find("actor-undated").is_some());
        click(&mut runtime, "actor-tab-Compare");
        assert!(runtime.find("actor-comparison").is_some());
        click(&mut runtime, "actor-tab-Brief");
        assert!(runtime.find("actor-brief").is_some());
        assert_eq!(runtime.state.brain.selected_actor.as_deref(), Some("first"));
        assert!(runtime.state.intents.is_empty());
    }
}
