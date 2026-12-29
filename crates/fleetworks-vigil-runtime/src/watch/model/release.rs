//! Standalone student. Keep the feature order in sync with release_vigil.py.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    schema: String,
    actions: [Action; ACTIONS.len()],
    teacher_sha256: String,
    pub(super) threshold: f32,
    weights: [[f32; 21]; ACTIONS.len()],
    #[serde(skip)]
    pub(super) checkpoint_sha256: String,
}

impl Model {
    pub(super) fn load(bytes: &[u8]) -> Option<Self> {
        let mut model: Self = serde_json::from_slice(bytes).ok()?;
        if model.schema != VERSION
            || model.actions != ACTIONS
            || !(0.5..=1.).contains(&model.threshold)
            || model.teacher_sha256
                != "ec42f91af66e82940ade563b378bc36be6580dae858c1c338dee4925f1176fbd"
            || !model
                .weights
                .iter()
                .flatten()
                .all(|w| w.is_finite() && w.abs() < 100.)
        {
            return None;
        }
        model.checkpoint_sha256 = format!("{:x}", Sha256::digest(bytes));
        Some(model)
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn logits(
        &self,
        history: &History<'_>,
        focus: &Observation,
    ) -> [f32; ACTIONS.len()] {
        self.logits_with_link(history, focus, false)
    }

    pub(super) fn logits_with_link(
        &self,
        history: &History<'_>,
        focus: &Observation,
        verified_file: bool,
    ) -> [f32; ACTIONS.len()] {
        let current = features(focus, focus, true);
        let mut x = [0_f32; 20];
        x[..11].copy_from_slice(&current[..11]);
        // Feed the existing binary relation, never boost a logit twice or
        // bypass eligibility, abstention or checkpoint validation.
        x[11] = f32::from(u8::from(verified_file && focus.kind == Kind::Request));
        let mut peak = 0_f32;
        let mut samples = 0;
        // Binary presence over the last ten minutes prevents burst amplification.
        for event in history.buckets[1..].iter().flatten().flatten() {
            let f = features(event, focus, false);
            match event.kind {
                Kind::File => {
                    x[11] = x[11].max(f[11]);
                    x[13] = x[13].max(f[13]);
                    x[14] = x[14].max(f[14]);
                }
                Kind::Request => {
                    x[12] = x[12].max(f[11]);
                    x[17] = x[17].max(f[11] * f[14]);
                }
                Kind::Socket => {
                    x[15] = x[15].max(f[12]);
                    x[16] = x[16].max(f[12] * f[15]);
                }
                Kind::Gap => x[18] = 1.,
                Kind::Interface if f[14] > 0. => {
                    peak = peak.max(f[16]);
                    samples += 1;
                }
                _ => {}
            }
        }
        if samples >= 2 && current[16] - peak > 2. / 30. {
            x[19] = 1.;
        }
        self.weights.each_ref().map(|w| affine(w, &x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn student_rejects_bad_schema_and_abstains_without_teacher() {
        let mut data: serde_json::Value = serde_json::from_slice(BUNDLED_CHECKPOINT).unwrap();
        data["schema"] = serde_json::json!("unexpected");
        assert!(Model::load(&serde_json::to_vec(&data).unwrap()).is_none());
        let focus = Observation {
            kind: Kind::Request,
            host: Some("test.invalid".into()),
            ..Observation::default()
        };
        let eligible = focus.eligible();
        let (_, receipt) = rank(&[], &focus, &eligible);
        assert_eq!(receipt.feature_schema, VERSION);
        assert_eq!(receipt.producer, None);
        assert_eq!(
            receipt.checkpoint_sha256.as_deref(),
            Some(BUNDLE_SHA256.as_str())
        );
        let mut model = Model::load(BUNDLED_CHECKPOINT).unwrap();
        model.weights = [[0.; 21]; ACTIONS.len()];
        model.threshold = 0.95;
        let (ranked, uncertain) = rank_with_model(&[], &focus, &eligible, Some(&model));
        assert_eq!(ranked[0], Action::Wait);
        assert_eq!(uncertain.producer, Some(ActionProducer::ConfidenceGuardV1));
        let (ranked, unavailable) = rank_with_model(&[], &focus, &eligible, None);
        assert_eq!(ranked, [Action::Wait]);
        assert_eq!(unavailable.reason, InferenceReason::ModelUnavailable);
    }
}
