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
            // Pool only the trained relations used by this event kind. In
            // particular, compute a rate only for matching interfaces.
            let same = |a: &Option<String>, b: &Option<String>| nonempty(a).is_some() && a == b;
            let subject = !event.subject.is_empty() && event.subject == focus.subject;
            match event.kind {
                Kind::File => {
                    if same(&event.host, &focus.host) {
                        x[11] = 1.;
                    }
                    if same(&event.sha256, &focus.sha256) {
                        x[13] = 1.;
                    }
                    if subject {
                        x[14] = 1.;
                    }
                }
                Kind::Request if same(&event.host, &focus.host) => {
                    x[12] = 1.;
                    if subject {
                        x[17] = 1.;
                    }
                }
                Kind::Socket if same(&event.ip, &focus.ip) => {
                    x[15] = 1.;
                    if same(&event.app, &focus.app) {
                        x[16] = 1.;
                    }
                }
                Kind::Gap => x[18] = 1.,
                Kind::Interface if subject => {
                    peak = peak.max(rate(event.sent, event.duration_ms as f32 / 1000.));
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
    fn verified_host_has_the_same_score_as_a_recent_match_and_never_stacks() {
        let model = Model::load(BUNDLED_CHECKPOINT).unwrap();
        let request = Observation {
            id: 3,
            at_ms: 600_000,
            kind: Kind::Request,
            host: Some("example.invalid".into()),
            ..Observation::default()
        };
        let file = Observation {
            id: 1,
            kind: Kind::File,
            host: request.host.clone(),
            ..Observation::default()
        };
        let past = [file.clone(), Observation { id: 2, ..file }];
        let empty = retain(&[], &request);
        let recent = retain(&past, &request);
        let expected = model.logits(&recent, &request);
        assert_ne!(model.logits(&empty, &request), expected);
        assert_eq!(model.logits_with_link(&empty, &request, true), expected);
        assert_eq!(model.logits_with_link(&recent, &request, true), expected);
    }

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
