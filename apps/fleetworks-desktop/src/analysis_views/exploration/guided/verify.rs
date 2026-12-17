//! Compare the selected group's stored aggregates, never an estimated denominator.
use super::*;
use fleetworks_contracts::analysis::{CHANGE_COMPARISON_COLUMNS, CHANGE_COMPARISON_TOTALS};

pub(super) fn columns(f: &Finding, pos: usize, kit: &Kit) -> Option<El> {
    let FindingData::Table { columns, rows } = f.data.as_ref()? else {
        return None;
    };
    let (base, extra) = columns.split_at_checked(CHANGE_COMPARISON_COLUMNS.len())?;
    if base != CHANGE_COMPARISON_COLUMNS || extra != CHANGE_COMPARISON_TOTALS {
        return None;
    }
    let c = f.chart.as_ref()?;
    let mark = c.marks.get(pos)?;
    let labels = c.comparison_labels.as_ref()?;
    let row = rows.get(mark.table_row?)?;
    if row.len() != columns.len() || row.first()? != &mark.label {
        return None;
    }
    let mut plot = rune::row()
        .key("guided-period-comparison")
        .w_full()
        .gap(7.0)
        .padding(12.0)
        .radius(10.0)
        .fill(hex("#0A121D"))
        .border(1.0, hex(STROKE));
    for (i, period) in labels.iter().enumerate() {
        let mut col = rune::col()
            .w(0.0)
            .grow(1.0)
            .gap(5.0)
            .child(label(period, 14.0, 550.0, MUTED, kit));
        let count = row[3 + i].parse::<u64>().ok()?;
        let total = &row[base.len() + i];
        let mean = &row[1 + i];
        for (name, value, active) in [
            (
                "ELIGIBLE ROWS".into(),
                super::super::profile::number(count),
                true,
            ),
            (
                format!("TOTAL {}", c.unit.to_uppercase()),
                total.clone(),
                false,
            ),
            (
                format!("MEAN {}", c.unit.to_uppercase()),
                mean.clone(),
                false,
            ),
        ] {
            col = col.child(
                rune::col()
                    .w_full()
                    .center()
                    .gap(5.0)
                    .padding(12.0)
                    .radius(7.0)
                    .fill(hex(if active { "#103236" } else { "#0B1521" }))
                    .border(1.0, hex(STROKE))
                    .child(cap(&name, kit))
                    .child(label(
                        value,
                        16.0,
                        600.0,
                        if active { ACCENT } else { INK },
                        kit,
                    )),
            );
        }
        plot = plot.child(col);
    }
    Some(plot)
}
