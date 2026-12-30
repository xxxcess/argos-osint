//! Opt-in native logit distillation. The simulator's feature schema is incompatible.
//! A miss always runs the original policy with the same retained evidence and mask.
use super::*;

pub(crate) const SCHEMA: &str = "watch-distilled-counts-v1";
const BYTES: &[u8] = include_bytes!("distilled-v1.json");
pub(super) static SHA: LazyLock<String> = LazyLock::new(|| format!("{:x}", Sha256::digest(BYTES)));
pub(super) static ENABLED: LazyLock<bool> =
    LazyLock::new(|| std::env::var("FLEETWORKS_DISTILLED_VIGIL").as_deref() == Ok("1"));
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Student {
    teacher_sha256: String,
    margins: [Option<f32>; ACTIONS.len()],
    weights: [Vec<f32>; ACTIONS.len()],
}

static STUDENT: LazyLock<Option<Student>> = LazyLock::new(|| {
    let s: Student = serde_json::from_slice(BYTES).ok()?;
    (s.weights.iter().all(|row| row.len() == 39)
        && s.weights.iter().flatten().all(|v| v.is_finite())
        && s.margins
            .iter()
            .flatten()
            .all(|m| m.is_finite() && *m >= 5.))
    .then_some(s)
});

pub(super) fn scores(
    model: &Model,
    history: &History<'_>,
    focus: &Observation,
    mask: u8,
) -> Option<[f32; ACTIONS.len()]> {
    let s = STUDENT.as_ref()?;
    if s.teacher_sha256 != model.checkpoint_sha256
        || !matches!(focus.kind, Kind::File | Kind::Request | Kind::Socket)
        || history.coverage.observed_gaps != 0
        || history.coverage.dropped_by_bucket_limit != 0
        || history.coverage.dropped_by_history_limit != 0
        || history.coverage.excluded_by_arrival_cutoff != 0
        || history.coverage.excluded_by_time_cutoff != 0
        || focus.eligible().len() != mask.count_ones() as usize
    {
        return None;
    }
    let mut x = [0.; 38];
    x[..11].copy_from_slice(&features(focus, focus, true)[..11]);
    for (bucket, events) in history.buckets.iter().enumerate() {
        for event in events.iter().flatten() {
            let row = features(event, focus, false);
            for i in 0..5 {
                x[11 + bucket * 5 + i] += row[11 + i];
            }
            for i in 0..7 {
                x[31 + i] += row[i];
            }
        }
    }
    let logits = s.weights.each_ref().map(|w| affine(w, &x));
    let (mut top, mut best, mut next) = (0, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (i, &value) in logits.iter().enumerate() {
        if mask & (1 << i) == 0 {
            continue;
        }
        if value > best {
            (top, best, next) = (i, value, best);
        } else {
            next = next.max(value);
        }
    }
    if ACTIONS[top] == Action::Wait || best - next < s.margins[top]? {
        return None;
    }
    // Lower bound on top probability even if all other scores tie for second.
    let bound = (1. + (mask.count_ones() - 1) as f32 * (next - best).exp()).recip();
    (bound > model.threshold).then_some(logits)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guarded_student_and_unavailable_teacher() {
        let cases: Vec<Case> = serde_json::from_slice(include_bytes!("probes.json")).unwrap();
        let mut accepted = 0;
        for case in &cases {
            let (focus, prior) = case.events.split_last().unwrap();
            let eligible = focus.eligible();
            let teacher = POLICY.as_ref();
            let (ranked, receipt) = routed(prior, focus, &eligible, teacher, true);
            let baseline = routed(prior, focus, &eligible, teacher, false);
            assert_eq!(ranked[0], baseline.0[0]);
            if receipt.feature_schema == SCHEMA {
                accepted += 1;
                assert_eq!(receipt.checkpoint_sha256.as_deref(), Some(SHA.as_str()));
                assert_eq!(receipt.producer, None);
                let mut wrong = Model::load(BUNDLED_CHECKPOINT).unwrap();
                wrong.checkpoint_sha256.clear();
                assert!(
                    scores(&wrong, &retain(prior, focus), focus, receipt.eligible_mask).is_none()
                );
            } else {
                assert_eq!(receipt, baseline.1);
            }
            assert_eq!(
                routed(prior, focus, &eligible, None, true).0,
                [Action::Wait]
            );
        }
        assert!(accepted > 0 && accepted < cases.len());
    }
    #[derive(Deserialize)]
    struct Case {
        events: Vec<Observation>,
        caller_eligible: Option<Vec<Action>>,
    }
    #[test]
    #[ignore = "requires FLEETWORKS_VIGIL_REPLAY exported with train.py --native-replay"]
    fn distilled_replay() {
        use std::io::BufRead;
        let file =
            std::fs::File::open(std::env::var_os("FLEETWORKS_VIGIL_REPLAY").unwrap()).unwrap();
        let mut hits = 0;
        let mut total = 0;
        let mut samples = [Vec::new(), Vec::new()];
        for line in std::io::BufReader::new(file).lines().skip(1) {
            let case: Case = serde_json::from_str(&line.unwrap()).unwrap();
            let (focus, prior) = case.events.split_last().unwrap();
            let legal = case.caller_eligible.unwrap();
            let mut run = |enabled: bool| {
                let start = std::time::Instant::now();
                let output = routed(prior, focus, &legal, POLICY.as_ref(), enabled);
                samples[usize::from(enabled)].push(start.elapsed().as_nanos());
                output
            };
            let (base, result) = if total % 2 == 0 {
                (run(false), run(true))
            } else {
                let with_student = run(true);
                (run(false), with_student)
            };
            assert_eq!(base.0[0], result.0[0]);
            assert_eq!(base.1.eligible_mask, result.1.eligible_mask);
            hits += usize::from(result.1.feature_schema == SCHEMA);
            total += 1;
        }
        assert_eq!(total, 1619);
        assert!(hits > 0);
        println!("distilled={hits} total={total}");
        for (enabled, mut times) in samples.into_iter().enumerate() {
            times.sort_unstable();
            println!(
                "enabled={enabled} p50_ns={} p95_ns={}",
                times[total / 2],
                times[total * 95 / 100]
            );
        }
    }
}
