use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Verification;

use super::cell;
use super::number;
use super::numeric;
use super::preview;
use super::profile;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;

pub(super) const MAX_FIELDS: usize = 6;
pub(super) const LEGACY_METHOD: &str =
    "Complete-case correlation PCA, bounded symmetric Jacobi eigensolver v1";
const SELECTION_ROWS: usize = 8;
const MIN_COMPLETE_ROWS: u64 = 8;
const MIN_EXPLAINED: f64 = 0.8;

/// A bounded numeric projection. Keep only parsed samples during field selection,
/// and online complete-case moments and evidence IDs during the rest of the scan.
pub(super) struct Projection {
    selection: Option<FieldSelection>,
    covariance: Option<Covariance>,
}

struct FieldSelection {
    fields: Vec<usize>,
    sample: Vec<(String, Vec<Cell>)>,
}

#[derive(Clone, Copy)]
enum Cell {
    Missing,
    Number(f64),
    Other,
}

impl Cell {
    fn read(row: &AnalysisRow, field: usize) -> Self {
        cell(row, field).map_or(Self::Missing, |value| {
            numeric(value).map_or(Self::Other, Self::Number)
        })
    }
}

struct Covariance {
    fields: Vec<usize>,
    complete: u64,
    means: [f64; MAX_FIELDS],
    products: [[f64; MAX_FIELDS]; MAX_FIELDS],
    evidence: Vec<String>,
}

impl Covariance {
    fn new(fields: Vec<usize>) -> Self {
        Self {
            fields,
            complete: 0,
            means: [0.0; MAX_FIELDS],
            products: [[0.0; MAX_FIELDS]; MAX_FIELDS],
            evidence: Vec::new(),
        }
    }

    // A later nonnumeric value invalidates the numeric type assumption for the fit.
    fn observe(&mut self, row_id: &str, cells: impl Iterator<Item = Cell>) -> bool {
        let mut values = [0.0; MAX_FIELDS];
        let mut missing = false;
        for (output, value) in values.iter_mut().take(self.fields.len()).zip(cells) {
            match value {
                Cell::Number(value) => *output = value,
                Cell::Missing => missing = true,
                Cell::Other => return false,
            }
        }
        if missing {
            return true;
        }
        self.complete += 1;
        let count = self.complete as f64;
        let scale = (count - 1.0) / count;
        let mut delta = [0.0; MAX_FIELDS];
        for (index, mean) in self.means.iter_mut().take(self.fields.len()).enumerate() {
            delta[index] = values[index] - *mean;
            *mean += delta[index] / count;
        }
        // Centered cross-products avoid subtracting two large raw sums.
        for (left, row) in self.products.iter_mut().take(self.fields.len()).enumerate() {
            for (right, product) in row
                .iter_mut()
                .enumerate()
                .take(self.fields.len())
                .skip(left)
            {
                *product += scale * delta[left] * delta[right];
            }
        }
        if self.evidence.len() < EVIDENCE_LIMIT {
            self.evidence.push(row_id.to_owned());
        }
        true
    }

    fn component(&self, dataset: &DatasetRef, rows: u64, total: Option<u64>) -> Option<Finding> {
        if self.complete < MIN_COMPLETE_ROWS || self.complete < rows - rows / 4 {
            return None;
        }
        let mut varying = Vec::new();
        for (index, row) in self.products.iter().enumerate().take(self.fields.len()) {
            let variance = row[index];
            if !variance.is_finite() || variance < 0.0 {
                return None;
            }
            if variance > f64::MIN_POSITIVE {
                varying.push((index, variance.sqrt()));
            }
        }
        if varying.len() < 2 {
            return None;
        }
        let mut correlations = [[0.0; MAX_FIELDS]; MAX_FIELDS];
        for (left, &(i, left_scale)) in varying.iter().enumerate() {
            correlations[left][left] = 1.0;
            for (right, &(j, right_scale)) in varying.iter().enumerate().skip(left + 1) {
                let correlation = self.products[i][j] / left_scale / right_scale;
                if !correlation.is_finite() || correlation.abs() > 1.0 + 1e-9 {
                    return None;
                }
                correlations[left][right] = correlation.clamp(-1.0, 1.0);
                correlations[right][left] = correlations[left][right];
            }
        }
        let (explained, axis) = principal_axis(correlations, varying.len())?;
        if explained < MIN_EXPLAINED {
            return None;
        }
        let mut finding = Finding::new(
            "First principal component".to_owned(),
            format!(
                "One component explains {:.1}% of the standardized variance across {} measures in {} of {rows} scanned rows.",
                explained * 100.0, varying.len(), self.complete
            ),
            "Complete-case online correlation PCA, symmetric Jacobi eigensolver v2".to_owned(),
            Verification::Estimated,
        );
        finding.denominator = Some(self.complete);
        finding.evidence.clone_from(&self.evidence);
        finding.data = table(
            &["Input field", "Axis weight"],
            varying
                .into_iter()
                .zip(axis)
                .map(|((index, _), weight)| {
                    vec![preview(&dataset.fields[self.fields[index]]), number(weight)]
                })
                .collect(),
        );
        finding.limitations.push(format!(
            "Field selection uses the first {SELECTION_ROWS} scanned records. The fit uses every scanned record with all selected values."
        ));
        if let Some(total) = total.filter(|&total| rows < total) {
            finding.limitations.push(format!(
                "Coverage is the first {rows} of {total} rows in source order."
            ));
        } else if total.is_none() {
            finding.limitations.push(
                "Total source coverage is unknown. Counts apply to the window read.".to_owned(),
            );
        }
        Some(finding)
    }
}

impl Projection {
    pub(super) fn new(
        scope: &AnalysisScope,
        dataset: &DatasetRef,
        fields: impl Iterator<Item = usize>,
    ) -> Self {
        let fields: Vec<_> = fields
            .filter(|&index| eligible_measure(scope, &dataset.fields[index]))
            .collect();
        let selection = (fields.len() >= 2).then(|| FieldSelection {
            fields,
            sample: Vec::with_capacity(SELECTION_ROWS),
        });
        Self {
            selection,
            covariance: None,
        }
    }

    pub(super) fn observe(&mut self, row: &AnalysisRow) {
        if let Some(selection) = &mut self.selection {
            selection.sample.push((
                row.id.clone(),
                selection
                    .fields
                    .iter()
                    .map(|&field| Cell::read(row, field))
                    .collect(),
            ));
            if selection.sample.len() == SELECTION_ROWS {
                self.covariance = self.selection.take().and_then(FieldSelection::fit);
            }
            return;
        }
        if let Some(covariance) = &mut self.covariance {
            let mut values = [Cell::Missing; MAX_FIELDS];
            for (value, &field) in values.iter_mut().zip(&covariance.fields) {
                *value = Cell::read(row, field);
            }
            if !covariance.observe(&row.id, values.into_iter()) {
                self.covariance = None;
            }
        }
    }

    pub(super) fn finding(
        &self,
        dataset: &DatasetRef,
        rows: u64,
        total: Option<u64>,
    ) -> Option<Finding> {
        self.covariance.as_ref()?.component(dataset, rows, total)
    }
}

impl FieldSelection {
    fn fit(self) -> Option<Covariance> {
        let positions: Vec<_> = (0..self.fields.len())
            .filter(|&index| {
                let mut present = 0;
                for (_, cells) in &self.sample {
                    match cells[index] {
                        Cell::Number(_) => present += 1,
                        Cell::Missing => {}
                        Cell::Other => return false,
                    }
                }
                present >= SELECTION_ROWS - SELECTION_ROWS / 4
            })
            .take(MAX_FIELDS)
            .collect();
        if positions.len() < 2 {
            return None;
        }
        let mut covariance = Covariance::new(
            positions
                .iter()
                .map(|&position| self.fields[position])
                .collect(),
        );
        for (row_id, cells) in self.sample {
            covariance.observe(&row_id, positions.iter().map(|&index| cells[index]));
        }
        Some(covariance)
    }
}

fn eligible_measure(scope: &AnalysisScope, name: &str) -> bool {
    let is_role = [&scope.group_field, &scope.order_field, &scope.target_field]
        .into_iter()
        .any(|role| role.as_deref() == Some(name));
    let role_terms = [
        "category",
        "class",
        "code",
        "date",
        "datetime",
        "epoch",
        "group",
        "index",
        "label",
        "month",
        "outcome",
        "sequence",
        "status",
        "step",
        "target",
        "timestamp",
        "turn",
        "week",
        "year",
    ];
    let name_lower = name.to_ascii_lowercase();
    !is_role
        && !profile::identifier(name)
        && !["day", "order", "time"].contains(&name_lower.as_str())
        && !name_lower.ends_with("_at")
        && !name_lower
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|part| role_terms.contains(&part))
}

pub(super) fn legacy_first_component(source: &Source<'_>, fields: &[usize]) -> Option<Finding> {
    if fields.len() < 2 {
        return None;
    }
    let mut complete = Vec::new();
    for row in source.rows {
        let mut values = [0.0; MAX_FIELDS];
        if values.iter_mut().zip(fields).all(|(output, &field)| {
            if let Some(value) = cell(row, field).and_then(numeric) {
                *output = value;
                true
            } else {
                false
            }
        }) {
            complete.push((row.id.as_str(), values));
        }
    }
    if complete.len() < 8 {
        return None;
    }
    let count = complete.len() as f64;
    let moments: Vec<_> = (0..fields.len())
        .map(|field| {
            let mean = complete
                .iter()
                .map(|(_, values)| values[field])
                .sum::<f64>()
                / count;
            let deviation = (complete
                .iter()
                .map(|(_, values)| (values[field] - mean).powi(2))
                .sum::<f64>()
                / count)
                .sqrt();
            (mean, deviation)
        })
        .collect();
    if moments
        .iter()
        .any(|(_, deviation)| *deviation <= f64::MIN_POSITIVE)
    {
        return None;
    }
    let mut correlations = [[0.0; MAX_FIELDS]; MAX_FIELDS];
    for (_, values) in &mut complete {
        for (value, &(mean, deviation)) in values.iter_mut().zip(&moments) {
            *value = (*value - mean) / deviation;
        }
        for (left, &value) in values.iter().take(fields.len()).enumerate() {
            for (right, &other) in values.iter().take(fields.len()).enumerate() {
                correlations[left][right] += value * other / count;
            }
        }
    }
    let (explained, axis) = principal_axis(correlations, fields.len())?;
    let mut finding = source.finding(
        "First principal component",
        format!(
            "The first component explains {:.1}% of standardized variance in {} complete rows.",
            explained * 100.0,
            complete.len()
        ),
        LEGACY_METHOD,
        Verification::Estimated,
    );
    finding.denominator = Some(complete.len() as u64);
    finding.evidence = complete
        .iter()
        .take(EVIDENCE_LIMIT)
        .map(|&(id, _)| id.to_owned())
        .collect();
    finding.data = table(
        &["Input field", "Axis weight"],
        fields
            .iter()
            .zip(axis)
            .map(|(&field, weight)| vec![preview(&source.dataset.fields[field]), number(weight)])
            .collect(),
    );
    finding.limitations.push("Axis weights describe variation in the analyzed window. Only complete rows contribute to PCA.".to_owned());
    Some(finding)
}

fn principal_axis(
    mut matrix: [[f64; MAX_FIELDS]; MAX_FIELDS],
    size: usize,
) -> Option<(f64, [f64; MAX_FIELDS])> {
    const TOLERANCE: f64 = 1e-10;
    let mut eigenvectors = [[0.0_f64; MAX_FIELDS]; MAX_FIELDS];
    for (index, row) in eigenvectors.iter_mut().enumerate().take(size) {
        row[index] = 1.0;
    }
    let trace: f64 = matrix
        .iter()
        .enumerate()
        .take(size)
        .map(|(index, row)| row[index])
        .sum();
    for _ in 0..(8 * size * size) {
        let mut largest = (0, 1);
        for (left, row) in matrix.iter().enumerate().take(size) {
            for (right, value) in row.iter().enumerate().take(size).skip(left + 1) {
                if value.abs() > matrix[largest.0][largest.1].abs() {
                    largest = (left, right);
                }
            }
        }
        let (left, right) = largest;
        let off_diagonal = matrix[left][right];
        if off_diagonal.abs() <= TOLERANCE {
            let mut sorted: Vec<_> = (0..size)
                .map(|index| (index, matrix[index][index]))
                .collect();
            sorted.sort_by(|(_, a), (_, b)| b.total_cmp(a));
            let (index, value) = sorted[0];
            if value - sorted[1].1 <= TOLERANCE || trace <= TOLERANCE {
                return None;
            }
            let mut axis = eigenvectors.map(|row| row[index]);
            let sign_pivot = axis
                .iter()
                .copied()
                .max_by(|a, b| a.abs().total_cmp(&b.abs()))?;
            if sign_pivot.is_sign_negative() {
                axis = axis.map(|value| -value);
            }
            return Some(((value / trace).clamp(0.0, 1.0), axis));
        }
        let (diagonal_left, diagonal_right) = (matrix[left][left], matrix[right][right]);
        let angle = (2.0 * off_diagonal).atan2(diagonal_right - diagonal_left) / 2.0;
        let (sine, cosine) = angle.sin_cos();
        for (index, vector) in eigenvectors.iter_mut().enumerate().take(size) {
            let (a, b) = (vector[left], vector[right]);
            vector[left] = cosine * a - sine * b;
            vector[right] = sine * a + cosine * b;
            if index == left || index == right {
                continue;
            }
            let (a, b) = (matrix[index][left], matrix[index][right]);
            let rotated_left = cosine * a - sine * b;
            let rotated_right = sine * a + cosine * b;
            matrix[index][left] = rotated_left;
            matrix[left][index] = rotated_left;
            matrix[index][right] = rotated_right;
            matrix[right][index] = rotated_right;
        }
        matrix[left][left] = cosine.powi(2) * diagonal_left - 2.0 * cosine * sine * off_diagonal
            + sine.powi(2) * diagonal_right;
        matrix[right][right] = sine.powi(2) * diagonal_left
            + 2.0 * cosine * sine * off_diagonal
            + cosine.powi(2) * diagonal_right;
        matrix[left][right] = 0.0;
        matrix[right][left] = 0.0;
    }
    None
}
