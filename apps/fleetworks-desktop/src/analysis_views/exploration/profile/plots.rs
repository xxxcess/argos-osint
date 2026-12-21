//! Only render saved bins. Raw rows cannot be recovered from co-occurrence counts.
use std::rc::Rc;

use fleetworks_contracts::analysis::{
    ChartData, ChartKind, ChartMark, ExplorationContext, FieldHistogram, PairGrid,
};
use rune::{El, LineCap, Shape};
use rune_kit::Kit;

use super::{hex, lesson_heading, line, number, quiet, visuals, CYAN};

const BINS: usize = 8;

fn total(counts: &[u64]) -> Option<u64> {
    counts.iter().try_fold(0_u64, |sum, &n| sum.checked_add(n))
}

pub(super) fn histogram_for(source: &ExplorationContext, index: usize) -> Option<&FieldHistogram> {
    let field = source.observed_fields.get(index)?;
    let hist = source.histograms.iter().find(|h| h.field == index)?;
    if hist.counts.len() != BINS
        || hist.edges.len() != BINS + 1
        || hist.counts.iter().filter(|&&n| n > 0).count() < 2
        || field.numeric != source.rows_profiled.checked_sub(field.missing)?
        || total(&hist.counts)? != field.numeric
    {
        return None;
    }
    let mut previous = f64::NEG_INFINITY;
    for edge in &hist.edges {
        let value = edge.parse::<f64>().ok()?;
        if !value.is_finite() || value <= previous {
            return None;
        }
        previous = value;
    }
    Some(hist)
}

pub(super) fn valid_pair(source: &ExplorationContext, pair: &PairGrid) -> bool {
    let (Some(x), Some(y)) = (histogram_for(source, pair.x), histogram_for(source, pair.y)) else {
        return false;
    };
    if pair.x == pair.y
        || pair.counts.len() != BINS * BINS
        || pair.counts.iter().filter(|&&n| n > 0).count() < 2
    {
        return false;
    }
    let Some(overlap) = total(&pair.counts) else {
        return false;
    };
    if overlap
        < source.observed_fields[pair.x]
            .numeric
            .saturating_sub(source.observed_fields[pair.y].missing)
    {
        return false;
    }
    // Each co-occurrence uses one numeric observation from each marginal.
    (0..BINS).all(|bin| {
        let row = &pair.counts[bin * BINS..(bin + 1) * BINS];
        row.iter().sum::<u64>() <= y.counts[bin]
            && pair.counts.iter().skip(bin).step_by(BINS).sum::<u64>() <= x.counts[bin]
    })
}

pub(super) fn distribution(
    hist: &FieldHistogram,
    name: &str,
    width: f32,
    selected: Option<usize>,
    kit: &Kit,
) -> El {
    let mut body = rune::col()
        .min_w(0.0)
        .gap(10.0)
        .key("studio-profile-histogram")
        .child(lesson_heading(
            format!("Where do values of {name} cluster?"),
            kit,
        ));
    let peak = hist
        .counts
        .iter()
        .enumerate()
        .max_by_key(|(_, v)| *v)
        .map(|(index, _)| index);
    let marks = hist
        .edges
        .windows(2)
        .zip(&hist.counts)
        .map(|(edges, &count)| {
            let mut mark = ChartMark::new(format!("{} to < {}", edges[0], edges[1]), count.into());
            mark.bounds = Some([edges[0].parse().ok()?, edges[1].parse().ok()?]);
            Some(mark)
        })
        .collect::<Option<Vec<_>>>();
    let chart = marks.and_then(|marks| {
        let mut chart = ChartData::new(ChartKind::Histogram, "Rows", marks);
        chart.x_label = Some(name.to_owned());
        visuals::chart_with_selection(
            &chart,
            0,
            width,
            selected.or(peak),
            Rc::new(|state, index, key, tx| {
                if let Some(run) = state.analysis.exploration.as_mut() {
                    run.studio.profile_bin = Some(index);
                    tx.focus(key.to_owned(), tx.focus_visible());
                }
            }),
            kit,
        )
    });
    if let Some(chart) = chart {
        body = body.child(chart).child(
            line(
                "Each bar counts numeric values in one range. Select a bar to see its count.",
                kit,
            )
            .wrap(),
        );
    } else {
        for (bounds, count) in hist.edges.windows(2).zip(&hist.counts) {
            body = body.child(
                line(
                    format!("{} to < {} · {}", bounds[0], bounds[1], number(*count)),
                    kit,
                )
                .wrap_anywhere(),
            );
        }
    }
    body
}

pub(super) fn scatter(
    source: &ExplorationContext,
    pair: &PairGrid,
    width: f32,
    viewport_height: f32,
    kit: &Kit,
) -> El {
    let (Some(x), Some(y)) = (histogram_for(source, pair.x), histogram_for(source, pair.y)) else {
        return line("No paired numeric ranges available.", kit);
    };
    let x_name = &source.observed_fields[pair.x].name;
    let y_name = &source.observed_fields[pair.y].name;
    let dx = (width - 68.0) / BINS as f32;
    // Reserve space for the heading, axis labels, explanation and lesson navigation.
    let preferred_row_height = if width < 600.0 { 18.0 } else { 26.0 };
    let dy = ((viewport_height - 206.0) / BINS as f32).clamp(9.0, preferred_row_height);
    let bottom = BINS as f32 * dy + 8.0;
    let left = 56.0;
    let mut shape = Shape::new();
    for i in 0..=BINS {
        let row = bottom - i as f32 * dy;
        shape = shape.line(
            [left, row],
            [width - 12.0, row],
            1.0,
            LineCap::Butt,
            kit.c.border_base.alpha(0.55),
        );
    }
    let max = pair.counts.iter().copied().max().unwrap_or(1).max(1);
    let mut description = Vec::new();
    for (i, &count) in pair.counts.iter().enumerate().filter(|(_, n)| **n > 0) {
        let col = i % BINS;
        let row = i / BINS;
        let cx = left + (col as f32 + 0.5) * dx;
        let cy = bottom - (row as f32 + 0.5) * dy;
        let size = (count as f32 / max as f32).sqrt() * dx.min(dy) * 0.9;
        shape = shape.line([cx, cy], [cx + 0.01, cy], size, LineCap::Round, hex(CYAN));
        description.push(format!(
            "{} to < {} by {} to < {}: {count}",
            x.edges[col],
            x.edges[col + 1],
            y.edges[row],
            y.edges[row + 1]
        ));
    }
    let mut frame = rune::row()
        .w(width)
        .h(bottom + 24.0)
        .role("group")
        .label(format!("{x_name} by {y_name}, row counts by numeric range"))
        .description(description.join(", "))
        .child(
            rune::canvas(shape)
                .size(width, bottom + 24.0)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        );
    for i in [0, BINS / 2, BINS] {
        let xx = (left + i as f32 * dx - 20.0).min(width - 48.0);
        frame = frame
            .child(
                quiet(&x.edges[i], kit)
                    .w(48.0)
                    .truncate()
                    .absolute(xx, bottom + 4.0),
            )
            .child(
                quiet(&y.edges[i], kit)
                    .w(52.0)
                    .truncate()
                    .absolute(0.0, bottom - i as f32 * dy - 7.0),
            );
    }
    rune::col()
        .key("studio-profile-scatter")
        .min_w(0.0)
        .gap(8.0)
        .child(lesson_heading(
            format!("How do {x_name} and {y_name} vary together?"),
            kit,
        ))
        .child(quiet(y_name, kit).wrap_anywhere())
        .child(frame)
        .child(quiet(x_name, kit).wrap_anywhere())
        .child(
            line(
                format!(
                    "{} rows contain both numbers. Larger dots mean more rows in those two ranges.",
                    number(pair.counts.iter().sum())
                ),
                kit,
            )
            .wrap(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::ProfileColumn;

    #[test]
    fn inconsistent_saved_counts_do_not_create_lessons() {
        let mut columns = vec![
            ProfileColumn::new("A".into()),
            ProfileColumn::new("B".into()),
        ];
        for column in &mut columns {
            column.numeric = 8;
        }
        let mut context = ExplorationContext::new(
            String::new(),
            String::new(),
            columns,
            8,
            vec![],
            String::new(),
        );
        context.histograms = (0..2)
            .map(|field| FieldHistogram {
                field,
                counts: vec![1; 8],
                edges: (0..=8).map(|i| i.to_string()).collect(),
            })
            .collect();
        let mut pair = PairGrid {
            x: 1,
            y: 0,
            counts: (0..64).map(|i| u64::from(i % 9 == 0)).collect(),
        };
        assert!(valid_pair(&context, &pair));
        pair.counts[0] = 0;
        assert!(!valid_pair(&context, &pair));
        pair.counts[1] = 1;
        assert!(!valid_pair(&context, &pair));
        pair.counts[1] = u64::MAX;
        assert!(!valid_pair(&context, &pair));
        context.histograms[0].edges[2] = "NaN".into();
        assert!(histogram_for(&context, 0).is_none());
        context.observed_fields[1].missing = 9;
        assert!(histogram_for(&context, 1).is_none());
    }
}
