use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Verification;

use super::cell;
use super::number;
use super::numeric;
use super::preview;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;

pub(super) const MAX_FIELDS: usize = 6;

pub(super) fn first_component(source: &Source<'_>, fields: &[usize]) -> Option<Finding> {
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
        "Complete-case correlation PCA, bounded symmetric Jacobi eigensolver v1",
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
