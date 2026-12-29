//! A second opinion only for validated, full-profile weekly comparisons.
//! Fit and normalization are folded together by fit_change_fallback.py.
use super::{CandidateSet, CompleteModel, Lens};
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Calibration {
    student: String,
    bias: f64,
    weights: Vec<f64>,
}

static FIT: LazyLock<Option<Calibration>> =
    LazyLock::new(|| serde_json::from_str(include_str!("change_fallback.json")).ok());

fn summarize<const N: usize>(rows: &[[f32; N]], out: &mut Vec<f64>) {
    let n = rows.len() as f64;
    let mut mean = [0.; N];
    let mut peak = [0_f64; N];
    for row in rows {
        for (i, &x) in row.iter().enumerate() {
            mean[i] += f64::from(x) / n;
            peak[i] = peak[i].max(f64::from(x));
        }
    }
    let mut variance = [0.; N];
    for row in rows {
        for (i, &x) in row.iter().enumerate() {
            variance[i] += (f64::from(x) - mean[i]).powi(2) / n;
        }
    }
    out.push(n);
    out.extend(mean);
    out.extend(variance.map(f64::sqrt));
    out.extend(peak);
}

impl CompleteModel {
    pub(crate) fn change_fallback(&self, input: &CandidateSet, score: f32) -> Option<f64> {
        let fit = FIT.as_ref()?;
        // The fitted population has exactly three columns, one per role.
        // Never reinterpret user checkpoints, sampled scores or upper bounds.
        if self.digest != fit.student
            || !input.eligible
            || input.lens != Lens::ChangeInvestigation
            || input.columns.len() != 3
            || input.pairs.len() != 3
            || !input.valid()
            || !score.is_finite()
            || score > self.abstain_logit()
        {
            return None;
        }
        let mut v = Vec::with_capacity(54);
        v.extend([f64::from(score - self.abstain_logit()), 1., 0., 0.]);
        summarize(&input.columns, &mut v);
        summarize(&input.pairs, &mut v);
        if fit.weights.len() != v.len() {
            return None;
        }
        let z = fit.bias + fit.weights.iter().zip(v).map(|(w, x)| w * x).sum::<f64>();
        (z.is_finite() && z > 0.).then_some(z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_qualified_student_can_recover_a_declined_change() {
        let model = CompleteModel::from_json(include_bytes!(
            "../../../../services/api-host/models/students/analysis-deep-sets.json"
        ))
        .unwrap();
        let mut input: CandidateSet = serde_json::from_str(
            r#"{
  "lens": "change_investigation",
  "eligible": true,
  "columns": [
    [
      1.0,
      0.0,
      1.0,
      0.13333334,
      1.0,
      0.15,
      1.0,
      1.0,
      0.0,
      0.0,
      0.0,
      0.0
    ],
    [
      1.0,
      0.0,
      0.0,
      0.033333335,
      0.0,
      0.5,
      0.0,
      0.0,
      1.0,
      0.0,
      0.0,
      0.0
    ],
    [
      1.0,
      1.0,
      0.0,
      0.033333335,
      0.0,
      0.5,
      0.0,
      0.0,
      0.0,
      1.0,
      0.0,
      0.0
    ]
  ],
  "pairs": [
    [
      1.0,
      0.0,
      0.96666664,
      0.11666667
    ],
    [
      1.0,
      0.0,
      0.96666664,
      0.11666667
    ],
    [
      1.0,
      0.0,
      0.0,
      0.5
    ]
  ]
}"#,
        )
        .unwrap();
        let score = model.score(&input).unwrap();
        assert!(score <= model.abstain_logit());
        assert!(model.change_fallback(&input, score).is_some());
        let teacher = CompleteModel::from_json(include_bytes!(
            "../../../../services/api-host/models/analysis-deep-sets.json"
        ))
        .unwrap();
        assert!(teacher.change_fallback(&input, score).is_none());
        assert!(model.change_fallback(&input, f32::NAN).is_none());
        input.eligible = false;
        assert!(model.change_fallback(&input, score).is_none());
        input.eligible = true;
        input.lens = Lens::EntityLinkReview;
        assert!(model.change_fallback(&input, score).is_none());
    }
}
