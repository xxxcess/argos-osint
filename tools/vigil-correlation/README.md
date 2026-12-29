# Vigil evidence correlation architecture pilot

Research-only synthetic test initially run on nightly `e568df7f2fd39e239b26899d82a0fa87770a5949`. The offline scripts come from `4b579645c1042ac2f86c6978e27826cacf41bb03`, with a guard for wholly missing streams and an eligible-negative report added for this integration. [Correlation pilot](https://github.com/xxxcess/argos-osint/pull/219)
The deployed Vigil Deep Sets/GRU read-only check selector remains unchanged.
No native collector, packet or filesystem access, third-party provider, remediation,
BBK mode or production checkpoint is involved.

## Comparison

A: deterministic observed-data rule, including typed attribution and event-time
comparison. Tune its two salience thresholds on independent calibration only.
B: two-hop shared-weight relational GNN with coverage-aware node pooling (`mean`, `max`, and observed node fraction) and masked temporal `mean`+`max` pooling.
C: same 2-hop R-GNN with a shared per-node GRU tracking persistent entity slots plus a permutation-invariant persistent entity-trajectory readout (`final`, `peak`, `mean`, and per-entity observation fraction pooled with `mean` and `max`). A missing node retains history but contributes no current evidence.
D: C plus 4-head masked temporal attention pooling over valid time states.
E: D plus separately supervised domain-anomaly and evidence-node heads (the evidence head also reads each entity's persistent final trajectory state).
All graph arms have a LayerNorm fusion layer and linear primary six-class correlation head.
The auxiliary heads are not fed ground-truth labels at inference. Losses include
masked BCE (0.30 domain; 0.20 evidence); unknown domains and absent nodes
contribute no auxiliary target. Evidence labels mark supporting synthetic
observations, not real-world causal proof. Risk/severity and finer onset/scope
output heads are future evaluation, not covered by this pilot.

First compare fixed width 24, then train B/C/D at the integer width closest to
E(24)'s parameter count as capacity sensitivity arms. This is not perfect
parameter matching. Recurrence tracks consistently scoped observed entities,
with no raw identifiers or identity as a feature. All learned arms use identical
seeds, training session budget, shuffle schedule, 10 epochs, 128 sessions/batch,
480 cosine-annealed AdamW updates (`lr 0.005 -> 0.0003`, `weight_decay 0.01`),
final-3-epoch SWA, inverse-square-root training-class weights with mild label
smoothing (`0.03`), and single CPU thread.
No hyperparameter search after held-out evaluation. Five seeds; A repeats its
deterministic outputs for paired reporting and timing (no model fitting).

## Inputs and outputs

Each graph contains 10 time slots, 6 typed nodes per slot, 16 features and 5
typed edge channels. Synthetic file and network observations have differing
normalized signatures, benign high-volume/novelty lookalikes, partially
observable maintenance context, unrelated and same-actor activity.
Event relationships distinguish observed actor attribution from timing alone.
No root paths, content, packet payload, real traffic, user data, or BBK replays.
Latent classes are distinct from evidence-supported decisions at the arrival
cutoff: routine, file_only, network_only, independent, linked, uncertain.
Linked means two unusual observations have supported common attribution and
a temporal relationship; it never proves transmission, causality or harm.
Independent means separate attribution in this synthetic task, not proof of
an absence of any relationship. Complete coverage does not imply attribution.

The seven profiles are complete, missing_file, missing_network, intermittent,
missing_attribution, delayed and both_missing. Training uses a mixture.
When an entire stream is missing the cross-domain label is uncertain, even if
the visible domain permits a domain-specific finding. E and A also report
available-domain performance in these slices. Delays respect the cutoff and
retain the latest delivered source row if arrivals collide in one slot.
File and network collectors/detectors are abstracted as synthetic features;
no actual native pipeline or earlier Vigil detector outputs are evaluated.

## Evaluation and selection

Five train seeds have 6,144 sessions each; one separate calibration cohort has
2,048 sessions. Same immutable test arrays across all fits: two fresh shifted
cohorts (512 sessions each) of each profile, plus 512 mixed nominal sessions.
Test shifts increase noise, benign overlap, attribution gaps, and late/sparse
coverage. No real telemetry or deployment prevalence implied. Data digests and
class support are recorded and asserted across seeds.
Primary ranking uses mean pooled shifted six-class macro-F1 among arms with
mean test false-link rate <=5%; the confidence threshold targets at most 5%
on nonlinked **calibration** sessions, not a guarantee on shifted or real data.
Report per-profile results and raw vs calibrated predictions, paired seed
variability, linked recall/precision, uncertain recall, and p95 single-session
CPU latency. A shared explicit structural guard replaces predicted links with
uncertain where there is no visible common attribution/timing/salience support.
Report both raw unsupported links and zero allowed by construction. The guard
can be true for benign or incidental activity. Lack of unsupported emissions
does not mean all emitted links are correct; false-link metric also includes
mistakes when the guard is satisfied. Confidence rejection maps to uncertain.
A valid single-domain finding remains possible without cross-domain resolution;
the main class alone is not a domain detector. Auxiliary targets remain
unverified against real cases.

Integration reports include guard-eligible negative counts and 95% Wilson intervals for each held-out profile and model seed. A profile without eligible negatives has unknown false-link rate. Test cohorts shared across seeds are reported separately to preserve their support counts. The calibrated output resolves wholly missing streams as uncertain, while separately measured domain predictions stay available in the report.

PyTorch and NumPy on GitHub Ubuntu hosted CPU. Latency includes single-session
preconstructed array conversion and inference, excludes graph assembly/storage/
collection. Parameter bytes exclude runtime, activation and library overhead.
A and E domain F1 use valid domain masks. Evidence F1 uses observed nodes.

## Reproduce

Python 3.12, NumPy 2.3.5 and PyTorch CPU 2.8.0. From repository root, in isolated
research state:
```sh
python tools/vigil-correlation/scenarios.py
python tools/vigil-correlation/models.py
for seed in 31 47 59 71 89; do
  python tools/vigil-correlation/run.py --seed "$seed" --output "results/seed-$seed.json"
done
python tools/vigil-correlation/summarize.py results --output results/summary.json
```

GitHub Actions uses one job per seed, then an aggregate job checks all 40 rows,
test fingerprints, guard, fit budgets and calibration. A successful workflow
qualifies only this controlled experiment. No production promotion or merge.

## Finalist follow-up

The initial five-seed comparison completed successfully. The fixed-width D arm
led the pooled macro-F1 and the D width-26 capacity control led overall. The
5% aggregate threshold concealed higher false-link rates on cases with both
domains observed. This justified a focused follow-up (no architecture claims
from the first test are swept away). Use fresh calibration seed 850201 and
fresh shifted test seeds 860301/870401, keeping training seeds/data unchanged.
A, D, D_match and E use identical original fitting recipes where applicable.
F copies the trained width-24 D backbone and freezes every shared parameter,
then fits only E's auxiliary heads for 144 additional updates. F must produce
bit-identical primary logits to D on calibration and all tests. Compare whether
additional heads add useful outputs without sacrificing decision accuracy.
Calibrate on eligible nonlinked sessions only; use the same 5% calibration
target, inspect held-out candidate false-link rate and complete coverage rate,
and compare against ordinary pooled thresholds on these same fresh cohorts.
A's thresholds are tuned independently for the revised calibration objective.
The finalist runner asserts identical primary logits before recording the
frozen-head comparison. Keep finalists in their own output directory.

```sh
for seed in 31 47 59 71 89; do
  python tools/vigil-correlation/followup.py --seed "$seed" \
    --output "finalists/finalist-$seed.json"
done
```
