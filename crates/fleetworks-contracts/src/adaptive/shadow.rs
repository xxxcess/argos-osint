//! Only already admitted, retained data crosses this boundary. No raw text,
//! identifier or file content enters a tensor.
use super::pack;
use super::Domain;
use crate::analysis::AnalysisExploration;
use crate::watch::{nonempty, Action, Kind, Observation};

fn supports_defer(x: &[f32; 8], scores: &[f32; 7], margin: f32) -> bool {
    margin >= 0.
        && x[2] == 0.
        && x[3] == 0.
        && scores[0] < -margin
        && scores[1].max(scores[2]) > margin
}

fn summarize(domain: Domain, candidates: impl Iterator<Item = (String, [f32; 8])>) -> String {
    let start = std::time::Instant::now();
    let mut scored = Vec::new();
    let mut defer = true;
    let mut waiting = false;
    let mut candidates = candidates.peekable();
    for (label, x) in candidates.by_ref().take(12) {
        let Some((logits, priority, margin, digest)) = pack::score(domain, x) else {
            return "Shadow unavailable or invalid input · deterministic review".into();
        };
        defer &= supports_defer(&x, &logits, margin);
        waiting |= logits[2] > margin;
        scored.push((label, logits, digest, priority));
    }
    let Some((label, values, digest, _)) = scored.iter().rev().max_by(|a, b| a.3.total_cmp(&b.3))
    else {
        return "No supported shadow input · no model call".into();
    };
    let recommendation = if candidates.peek().is_some() {
        "partial review"
    } else if !defer {
        "continue"
    } else if domain == Domain::Vigil && waiting {
        "wait"
    } else {
        "stop"
    };
    let recipe = (3..7)
        .max_by(|&a, &b| values[a].total_cmp(&values[b]))
        .unwrap_or(6);
    let wait = if domain == Domain::Vigil {
        format!(" · wait {:.2}", values[2])
    } else {
        String::new()
    };
    format!("Unqualified shadow · {recommendation} · {} scored in {} µs · {label} · raw logits rank {:.2} · stop {:.2}{wait} · {} {:.2} · no action · SHA-256 {digest}",
        scored.len(),start.elapsed().as_micros(),values[0],values[1],pack::OUTPUTS[recipe],values[recipe])
}

/// Pair redundancy over retained bins only. Never claim full data coverage.
#[must_use]
pub fn workstation_shadow(snapshot: &AnalysisExploration) -> String {
    let ctx = &snapshot.context;
    if !snapshot.can_advance()
        || ctx.admission.as_ref().is_some_and(|receipt| {
            receipt.domain != Domain::Workstation
                || receipt.schema != 1
                || receipt.revision.as_ref() != Some(&snapshot.run.scope.revision)
        })
    {
        return "No matching publication · no model call".into();
    }
    summarize(
        Domain::Workstation,
        ctx.scatter.iter().filter_map(|grid| {
            if grid.x == grid.y || grid.counts.len() != 64 {
                return None;
            }
            let x = ctx.observed_fields.get(grid.x)?;
            let y = ctx.observed_fields.get(grid.y)?;
            let n = grid
                .counts
                .iter()
                .try_fold(0u64, |a, &b| a.checked_add(b))?;
            if n == 0 || n > ctx.rows_profiled || n > x.numeric || n > y.numeric {
                return None;
            }
            let occupied = grid.counts.iter().filter(|&&v| v > 0).count();
            let work = if ctx.rows_profiled > 256 { 3. } else { 2. };
            Some((
                format!("profile bins {} × {}", x.name, y.name),
                [
                    n.min(16) as f32 / 16.,
                    1. - n as f32 / ctx.rows_profiled as f32,
                    1. - occupied as f32 / n as f32,
                    0.,
                    work / 4.,
                    1.,
                    0.,
                    1.,
                ],
            ))
        }),
    )
}

fn key(event: &Observation, action: Action, host: bool) -> Option<&str> {
    match action {
        Action::FileHistory => nonempty(&event.sha256),
        Action::LinkHost => nonempty(&event.host),
        Action::Destination if host => nonempty(&event.host),
        Action::Destination | Action::Applications => nonempty(&event.ip),
        Action::ReviewJob | Action::Baseline => {
            (!event.subject.is_empty()).then_some(&event.subject)
        }
        Action::Wait => None,
    }
}

/// The focus is the last arrival, even when wall time moves backwards.
#[must_use]
pub fn vigil_shadow(events: &[Observation]) -> String {
    let Some((focus, prior)) = events.split_last() else {
        return "No retained observations".into();
    };
    if events.windows(2).any(|w| w[0].id >= w[1].id) {
        return "Invalid arrival order · no model call".into();
    }
    let history: Vec<_> = prior
        .iter()
        .rev()
        .filter(|e| {
            focus
                .at_ms
                .checked_sub(e.at_ms)
                .is_some_and(|age| age <= 3_600_000)
        })
        .take(32)
        .collect();
    let gap = history.iter().any(|e| e.kind == Kind::Gap);
    let n = history.len() as f32;
    summarize(
        Domain::Vigil,
        focus.eligible().into_iter().filter_map(|action| {
            let host = nonempty(&focus.host).is_some();
            let target = key(focus, action, host)?;
            let related: Vec<_> = history
                .iter()
                .copied()
                .filter(|e| key(e, action, host) == Some(target))
                .collect();
            let same: Vec<_> = related
                .iter()
                .copied()
                .filter(|e| e.kind == focus.kind)
                .collect();
            let link = matches!(
                action,
                Action::FileHistory | Action::LinkHost | Action::Applications | Action::Destination
            );
            let contrast = if action == Action::Baseline {
                let rates: Vec<_> = same
                    .iter()
                    .filter(|e| e.duration_ms > 0)
                    .map(|e| e.sent as f64 / e.duration_ms as f64)
                    .collect();
                if gap || rates.is_empty() || focus.duration_ms == 0 {
                    return None;
                }
                let baseline = rates.iter().sum::<f64>() / rates.len() as f64;
                let current = focus.sent as f64 / focus.duration_ms as f64;
                ((current - baseline).abs() / (current + baseline).max(1.)) as f32
            } else {
                related.len() as f32 / n.max(1.)
            };
            Some((
                format!("#{} {}", focus.id, action.label()),
                [
                    (n + 1.).min(16.) / 16.,
                    u8::from(gap) as f32,
                    contrast,
                    same.len().min(8) as f32 / 8.,
                    if link { 0.5 } else { 0.25 },
                    u8::from(link) as f32,
                    u8::from(!link) as f32,
                    n / (n + 1.),
                ],
            ))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{
        AnalysisRun, AnalysisScope, DatasetKey, ExplorationContext, Lens, PairGrid, ProfileColumn,
        PublishedProduct, RunMode, RunStatus, Stage, StageReceipt, StageStatus,
    };

    fn snapshot() -> AnalysisExploration {
        let mut run = AnalysisRun::new(
            "job".into(),
            AnalysisScope::new(DatasetKey::Actors, "revision".into()),
            Lens::Spectrum,
            RunMode::Full,
        );
        run.status = RunStatus::Completed;
        run.receipts = [Stage::Verify, Stage::Publish]
            .map(|stage| StageReceipt::new(stage, StageStatus::Complete))
            .to_vec();
        let fields = ["x", "y"].map(|name| {
            let mut f = ProfileColumn::new(name.into());
            f.numeric = 16;
            f
        });
        let mut context = ExplorationContext::new(
            "table".into(),
            "profile".into(),
            fields.to_vec(),
            16,
            vec![Lens::Spectrum, Lens::Nexus],
            "eligible".into(),
        );
        let mut counts = vec![0; 64];
        counts[0] = 10;
        counts[63] = 6;
        context.scatter.push(PairGrid { x: 0, y: 1, counts });
        let mut snapshot = AnalysisExploration::new(run, context);
        snapshot.publication = Some(PublishedProduct::new(Lens::Spectrum, "job".into()));
        snapshot
    }

    #[test]
    fn evidence_vetoes_stopping_even_with_confident_logits() {
        let scores = [-3., 2., -1., 0., 0., 0., 0.];
        assert!(supports_defer(&[0.; 8], &scores, 1.));
        assert!(!supports_defer(&[0.; 8], &scores, -1.));
        assert!(!supports_defer(&[0.; 8], &scores, 2.));
        for i in [2, 3] {
            let mut observed = [0.; 8];
            observed[i] = 0.1;
            assert!(!supports_defer(&observed, &scores, 1.));
        }
    }

    #[test]
    fn stale_and_unsupported_receipts_cannot_score() {
        let mut table = snapshot();
        table.context.scatter[0].counts[0] = u64::MAX;
        assert!(workstation_shadow(&table).contains("no model call"));
        table.run.receipts.clear();
        assert!(workstation_shadow(&table).contains("No matching publication"));
        let request = Observation {
            id: 1,
            kind: Kind::Request,
            host: Some("example.invalid".into()),
            ..Default::default()
        };
        assert!(vigil_shadow(&[request.clone(), request]).contains("Invalid arrival order"));
        assert!(vigil_shadow(&[Observation::default()]).contains("no model call"));
    }

    #[test]
    #[ignore = "requires pinned test package beside the test executable"]
    fn packaged_shadow_calls_both_heads() {
        let table = snapshot();
        let request = Observation {
            id: 1,
            kind: Kind::Request,
            host: Some("example.invalid".into()),
            ..Default::default()
        };
        let receipt = vigil_shadow(&[request]);
        assert!(receipt.contains("2 scored"), "{receipt}");
        assert!(!receipt.contains("example.invalid"));
        let receipt = workstation_shadow(&table);
        assert!(receipt.contains("1 scored"), "{receipt}");
    }
}
