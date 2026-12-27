//! Compact previews share their support checks and ordering with the full canvases.
use super::*;
use rune::{LineCap, Shape};

pub(super) fn cards(
    snapshot: &AnalysisExploration,
    candidates: &[(usize, &Finding)],
    step: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let wide = width >= 700.0;
    let mut grid = rune::col().min_w(0.0).w_full().gap(10.0);
    for pair in TABS.chunks(2) {
        let mut row = if wide { rune::row() } else { rune::col() }
            .w_full()
            .min_w(0.0)
            .gap(10.0);
        for &(product, title, key) in pair {
            let ranked = chapters(product, snapshot, candidates, step);
            let first = ranked.first().map(|(position, _)| candidates[*position].1);
            let mut tile = well().key(format!("{key}-preview")).child(
                rune::row().center_y().gap(8.0).child(finding_button(
                    ActionButton::new(title)
                        .key(format!("{key}-open"))
                        .icon(&icons::CHEVRON_RIGHT),
                    switch(Some(product), false, key),
                    true,
                    preferences,
                    kit,
                )),
            );
            let fields = &snapshot.context.observed_fields;
            if product == ProductFamily::Frontier {
                let count = fields.iter().filter(|f| f.missing > 0).count();
                tile = tile.child(
                    quiet(
                        format!("{} fields · {count} with missing values", fields.len()),
                        kit,
                    )
                    .wrap(),
                );
                for f in fields.iter().take(3) {
                    tile = tile.child(
                        rune::row()
                            .center_y()
                            .gap(8.0)
                            .child(quiet(&f.name, kit).w(112.0).truncate())
                            .child(meter(snapshot.context.rows_profiled, f.missing, kit)),
                    );
                }
            } else if product == ProductFamily::Synthesis && !ranked.is_empty() {
                for (i, (position, kind)) in ranked.iter().enumerate() {
                    tile = tile.child(
                        rune::row()
                            .gap(10.0)
                            .center_y()
                            .child(line(format!("{:02}", i + 1), kit).color(hex(MOLTEN_ACCENT)))
                            .child(quiet(discovery::label(*kind), kit).color(hex(ACCENT)))
                            .child(
                                line(&candidates[*position].1.title, kit)
                                    .min_w(0.0)
                                    .shrink()
                                    .truncate(),
                            ),
                    );
                }
            } else if let Some(f) = first {
                tile = tile
                    .child(line(&f.title, kit).wrap_anywhere())
                    .child(preview(f, kit));
            } else {
                tile = tile.child(quiet("No supported finding in this publication.", kit).wrap());
            }
            row = row.child(if wide {
                tile.w(0.0).grow(1.0)
            } else {
                tile.w_full()
            });
        }
        grid = grid.child(row);
    }
    grid
}

fn preview(f: &Finding, kit: &Kit) -> El {
    let ink = hex(ACCENT);
    let mut shape = Shape::new();
    let label;
    if let Some(FindingData::Graph { edges, .. }) = &f.data {
        let page = &edges[..edges.len().min(10)];
        let ends = |left| {
            page.iter()
                .map(|e| if left { &e.from } else { &e.to })
                .collect::<BTreeSet<_>>()
        };
        let a = ends(true);
        let b = ends(false);
        let y = |ids: &BTreeSet<&String>, key: &str| {
            (ids.iter()
                .position(|id| id.as_str() == key)
                .unwrap_or_default() as f32
                + 0.5)
                * 70.0
                / ids.len() as f32
        };
        for edge in page {
            let l = [10., y(&a, &edge.from)];
            let r = [206., y(&b, &edge.to)];
            let path = rune::Path::new()
                .move_to(l)
                .cubic_to([108., l[1]], [108., r[1]], r);
            shape = shape.stroke_path(&path, 1.6, LineCap::Round, ink.alpha(0.8));
            for [x, y] in [l, r] {
                shape = shape.line(
                    [x, y],
                    [x + 0.01, y],
                    7.,
                    LineCap::Round,
                    hex(MOLTEN_ACCENT),
                );
            }
        }
        label = format!("{} of {} links", page.len(), edges.len());
    } else if let Some(chart) = &f.chart {
        let n = chart.marks.len().min(24);
        let values = chart
            .marks
            .iter()
            .take(n)
            .map(|m| m.value.as_f64())
            .collect::<Option<Vec<_>>>();
        let Some(values) = values.filter(|v| v.iter().all(|x| x.is_finite() && *x >= 0.0)) else {
            return quiet(format!("{} marks", chart.marks.len()), kit);
        };
        let high = values.iter().copied().fold(0.0, f64::max);
        if high > 0.0 {
            let pitch = 216.0 / n as f32;
            for (i, value) in values.iter().enumerate() {
                let x = pitch * (i as f32 + 0.5);
                shape = shape.line(
                    [x, 67.],
                    [x, 67. - (value / high) as f32 * 62.],
                    (pitch * 0.62).min(18.),
                    LineCap::Butt,
                    if *value == high {
                        hex(MOLTEN_ACCENT)
                    } else {
                        ink
                    },
                );
            }
        }
        label = format!("{n} of {} values · {}", chart.marks.len(), chart.unit);
    } else if let Some(FindingData::Table { rows, columns }) = &f.data {
        return title_label(
            format!("{} rows × {} fields", rows.len(), columns.len()),
            kit,
        );
    } else {
        return quiet("No preview", kit);
    }
    rune::row()
        .center_y()
        .flex_wrap()
        .gap(10.0)
        .child(rune::canvas(shape).size(216., 70.).a11y_hidden())
        .child(quiet(label, kit).wrap_anywhere())
}

fn meter(total: u64, missing: u64, kit: &Kit) -> El {
    if total == 0 || missing > total {
        return quiet("Unknown", kit);
    }
    let part = (total - missing) as f32 / total as f32;
    rune::row()
        .grow(1.0)
        .min_w(0.)
        .h(8.)
        .gap(2.)
        .children((part > 0.).then(|| {
            rune::row()
                .w(0.)
                .grow(part * 100.)
                .h(8.)
                .radius(3.)
                .fill(hex(ACCENT))
        }))
        .children((part < 1.).then(|| {
            rune::row()
                .w(0.)
                .grow((1. - part) * 100.)
                .h(8.)
                .radius(3.)
                .fill(hex(MOLTEN_ACCENT))
        }))
}

pub(super) fn fields(
    snapshot: &AnalysisExploration,
    cursor: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    const PAGE: usize = 6;
    let ctx = &snapshot.context;
    let fields = &ctx.observed_fields;
    let total = ctx.rows_profiled;
    let cursor = cursor.min(fields.len().saturating_sub(1));
    let start = cursor / PAGE * PAGE;
    let mut main = well()
        .key("analysis-frontier-coverage")
        .child(title_label("Field coverage", kit));
    let Some(selected) = fields.get(cursor) else {
        return main.child(quiet("No field measurements in this profile.", kit).wrap());
    };
    main = main.child(
        rune::row()
            .flex_wrap()
            .gap(12.)
            .child(line("Present", kit).color(hex(ACCENT)))
            .child(line("Missing", kit).color(hex(MOLTEN_ACCENT)))
            .child(quiet(
                format!("{} rows profiled", counts::grouped_count(total)),
                kit,
            )),
    );
    for (i, f) in fields.iter().enumerate().skip(start).take(PAGE) {
        let readout = if f.missing <= total && total != 0 {
            format!("{} missing", counts::grouped_count(f.missing))
        } else {
            "Unknown".to_owned()
        };
        main = main.child(
            rune::row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(
                    finding_button(
                        ActionButton::new(f.name.clone())
                            .key(format!("analysis-frontier-field-{i}"))
                            .finish(finish(i == cursor))
                            .truncate_label(),
                        pick(i),
                        true,
                        preferences,
                        kit,
                    )
                    .checked(i == cursor)
                    .w(136.)
                    .help(&f.name),
                )
                .child(
                    rune::row()
                        .center_y()
                        .w(0.)
                        .grow(1.)
                        .gap(8.)
                        .child(meter(total, f.missing, kit))
                        .child(quiet(readout, kit).wrap()),
                )
                .children(
                    (width >= 570. && total > 0 && f.distinct_at_least <= total).then(|| {
                        let percent = (f.distinct_at_least as f32 / total as f32) * 100.;
                        rune::row()
                            .center_y()
                            .gap(8.)
                            .w(0.)
                            .grow(1.)
                            .child(
                                rune::row()
                                    .grow(1.)
                                    .h(8.)
                                    .radius(3.)
                                    .fill(kit.c.border_base)
                                    .children((percent > 0.).then(|| {
                                        rune::row()
                                            .w(0.)
                                            .grow(percent)
                                            .h(8.)
                                            .radius(3.)
                                            .fill(hex(ACCENT))
                                    }))
                                    .child(rune::row().w(0.).grow(100. - percent)),
                            )
                            .child(
                                quiet(
                                    format!(
                                        "≥ {} distinct",
                                        counts::grouped_count(f.distinct_at_least)
                                    ),
                                    kit,
                                )
                                .w(94.),
                            )
                    }),
                ),
        );
    }
    main = main.child(line(&selected.name, kit).wrap_anywhere()).child(
        rune::row().gap(16.).flex_wrap().children(
            [
                (selected.numeric, "Numeric"),
                (selected.temporal, "Time values"),
                (selected.distinct_at_least, "Distinct (min.)"),
            ]
            .map(|(value, title)| {
                rune::col()
                    .gap(2.)
                    .child(title_label(counts::grouped_count(value), kit).color(hex(ACCENT)))
                    .child(quiet(title, kit))
            }),
        ),
    );
    if fields.len() > PAGE {
        main = main.child(pager(cursor, fields.len(), "Field", preferences, kit));
    }
    main
}
