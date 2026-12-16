//! Streaming summaries for the native field guide. No values, row ids or
//! examples are retained. Doubling a bin width only merges whole bins.
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::FieldHistogram;
use fleetworks_contracts::analysis::PairGrid;
use serde::Deserialize;
use serde::Serialize;

const FIELDS: usize = 4;
const BINS: usize = 8;

#[derive(Debug, Deserialize, Serialize, Default)]
pub(in super::super) struct Distributions {
    axes: Vec<Axis>,
    pairs: Vec<PairGrid>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Axis {
    field: usize,
    // Width is a power of two. Integer offsets ensure exact boundaries
    // even after serializing and resuming a checkpoint.
    power: i32,
    start: i32,
    counts: [u64; BINS],
}

impl Axis {
    fn new(field: usize, value: f64) -> Self {
        let power = if value == 0.0 {
            -16
        } else {
            (value.abs().log2().floor() as i32 - 8).max(-1022)
        };
        Self {
            field,
            power,
            start: (value / 2_f64.powi(power)).floor() as i32,
            counts: [0; BINS],
        }
    }

    fn edge(&self, i: usize) -> f64 {
        f64::from(self.start + i as i32) * 2_f64.powi(self.power)
    }

    fn observe(&mut self, value: f64, pairs: &mut [PairGrid]) -> usize {
        while value < self.edge(0) || value >= self.edge(BINS) {
            // Expand by eight old bins, either on the left or on the right.
            // Make the start even so each new boundary is on the old grid.
            let shift = if value < self.edge(0) { BINS - 1 } else { 0 };
            let next = (self.start - shift as i32).div_euclid(2);
            let offset = (self.start - 2 * next) as usize;
            let remap = |i: usize| (i + offset) / 2;
            let mut bins = [0; BINS];
            for (i, count) in self.counts.iter().enumerate() {
                bins[remap(i)] += count;
            }
            self.counts = bins;
            for pair in pairs.iter_mut() {
                if pair.x != self.field && pair.y != self.field {
                    continue;
                }
                let mut grid = vec![0; BINS * BINS];
                for (index, count) in pair.counts.iter().enumerate() {
                    let (x, y) = (index % BINS, index / BINS);
                    let dest = if pair.x == self.field {
                        y * BINS + remap(x)
                    } else {
                        remap(y) * BINS + x
                    };
                    grid[dest] += count;
                }
                pair.counts = grid;
            }
            self.start = next;
            self.power += 1;
        }
        let i = ((value / 2_f64.powi(self.power)).floor() as i32 - self.start) as usize;
        self.counts[i] += 1;
        i
    }
}

impl Distributions {
    pub(in super::super) fn valid(&self, columns: usize, rows: u64) -> bool {
        let bounded = |counts: &[u64]| {
            counts
                .iter()
                .try_fold(0u64, |sum, n| sum.checked_add(*n))
                .is_some_and(|n| n <= rows)
        };
        let n = self.axes.len();
        n <= FIELDS
            && self.pairs.len() == n * n.saturating_sub(1) / 2
            && self.axes.iter().enumerate().all(|(y, axis)| {
                axis.field < columns
                    && (-1022..=340).contains(&axis.power)
                    && (-1024..=1024).contains(&axis.start)
                    && bounded(&axis.counts)
                    && self.axes[..y].iter().enumerate().all(|(x, previous)| {
                        let pair = &self.pairs[y * (y - 1) / 2 + x];
                        previous.field != axis.field
                            && pair.x == previous.field
                            && pair.y == axis.field
                            && pair.counts.len() == BINS * BINS
                            && bounded(&pair.counts)
                    })
            })
    }

    pub(in super::super) fn observe(&mut self, values: &[Option<String>]) {
        // Discover the first four numeric fields, including those with
        // leading blanks. An axis starts on its very first numeric row.
        if self.axes.len() < FIELDS {
            for (field, raw) in values.iter().enumerate() {
                if self.axes.iter().any(|a| a.field == field) {
                    continue;
                }
                if let Some(v) = raw
                    .as_deref()
                    .and_then(|s| crate::analysis::numeric(s.trim()))
                {
                    for other in &self.axes {
                        self.pairs.push(PairGrid {
                            x: other.field,
                            y: field,
                            counts: vec![0; BINS * BINS],
                        });
                    }
                    self.axes.push(Axis::new(field, v));
                    if self.axes.len() == FIELDS {
                        break;
                    }
                }
            }
        }
        let mut bins = [None; FIELDS];
        for (i, axis) in self.axes.iter_mut().enumerate() {
            if let Some(v) = values[axis.field]
                .as_deref()
                .and_then(|s| crate::analysis::numeric(s.trim()))
            {
                bins[i] = Some(axis.observe(v, &mut self.pairs));
            }
        }
        // Pairs are inserted in triangular order as each y axis arrives.
        for (y, &bin) in bins.iter().enumerate().skip(1) {
            if let Some(row) = bin {
                for (x, &other) in bins[..y].iter().enumerate() {
                    if let Some(col) = other {
                        self.pairs[y * (y - 1) / 2 + x].counts[row * BINS + col] += 1;
                    }
                }
            }
        }
    }

    pub(in super::super) fn attach(self, context: &mut ExplorationContext) {
        if !self.valid(context.observed_fields.len(), context.rows_profiled) {
            return;
        }
        for axis in self.axes {
            let Some(column) = context.observed_fields.get(axis.field) else {
                continue;
            };
            if axis.counts.iter().sum::<u64>() != column.numeric
                || column.numeric.checked_add(column.missing) != Some(context.rows_profiled)
                || axis.counts.iter().filter(|&&n| n != 0).count() < 2
            {
                continue;
            }
            context.histograms.push(FieldHistogram {
                field: axis.field,
                edges: (0..=BINS)
                    .map(|i| {
                        let edge = axis.edge(i);
                        if edge != 0.0 && !(0.001..1e7).contains(&edge.abs()) {
                            format!("{edge:e}")
                        } else {
                            edge.to_string()
                        }
                    })
                    .collect(),
                counts: axis.counts.to_vec(),
            });
        }
        let included = |field| context.histograms.iter().any(|h| h.field == field);
        context.scatter = self
            .pairs
            .into_iter()
            .filter(|pair| {
                included(pair.x)
                    && included(pair.y)
                    && pair.counts.iter().filter(|&&n| n > 0).count() >= 2
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::ProfileColumn;

    #[test]
    fn merged_bins_match_direct_counts_across_resume() {
        let mut summary = Distributions::default();
        let rows = [
            (None, 2.),
            (Some(50.), 1.),
            (Some(45.), 3.),
            (Some(100.), 60.),
            (Some(-110.), -7.),
            (Some(0.), 0.),
        ];
        for (i, (a, b)) in rows.iter().enumerate() {
            summary.observe(&[a.map(|v| v.to_string()), Some(b.to_string())]);
            if i == 2 {
                summary = serde_json::from_str(&serde_json::to_string(&summary).unwrap()).unwrap();
            }
        }
        assert!(summary.valid(2, 6));
        let mut columns = vec![
            ProfileColumn::new("A".into()),
            ProfileColumn::new("B".into()),
        ];
        columns[0].missing = 1;
        columns[0].numeric = 5;
        columns[1].numeric = 6;
        let mut context = ExplorationContext::new(
            String::new(),
            String::new(),
            columns,
            6,
            vec![],
            String::new(),
        );
        summary.attach(&mut context);
        assert_eq!(context.histograms.len(), 2);
        assert_eq!(context.scatter.len(), 1);
        let pair = &context.scatter[0];
        assert_eq!((pair.x, pair.y), (1, 0));
        let bin = |i: usize, v: f64| {
            context.histograms[i]
                .edges
                .iter()
                .position(|e| v < e.parse::<f64>().unwrap())
                .unwrap()
                - 1
        };
        let mut expected = vec![0; 64];
        for (a, b) in rows {
            if let Some(a) = a {
                expected[bin(1, a) * 8 + bin(0, b)] += 1;
            }
        }
        assert_eq!(pair.counts, expected);
    }

    #[test]
    fn missing_summary_and_mixed_fields_do_not_become_presentations() {
        let mut column = ProfileColumn::new("A".into());
        column.numeric = 2;
        let context = ExplorationContext::new(
            String::new(),
            String::new(),
            vec![column],
            3,
            vec![],
            String::new(),
        );
        let encoded = serde_json::to_string(&context).unwrap();
        assert!(!encoded.contains("histograms"));
        assert!(!encoded.contains("scatter"));
        let mut reopened: ExplorationContext = serde_json::from_str(&encoded).unwrap();
        let mut summary = Distributions::default();
        for raw in ["1", "text", "3"] {
            summary.observe(&[Some(raw.to_string())]);
        }
        summary.attach(&mut reopened);
        assert_eq!(reopened, context);
    }

    #[test]
    fn bounded_even_with_extremes_and_extra_fields() {
        let mut summary = Distributions::default();
        for raw in ["1e-300", "1e100", "-1e100", "0", "NaN"] {
            summary.observe(&vec![Some(raw.to_string()); 20]);
        }
        assert!(summary.valid(20, 5));
        assert_eq!(summary.axes.len(), 4);
        assert_eq!(summary.pairs.len(), 6);
        assert!(summary
            .pairs
            .iter()
            .all(|g| g.counts.iter().sum::<u64>() == 4));
        summary.pairs[0].counts.clear();
        assert!(!summary.valid(20, 5));
    }
}
