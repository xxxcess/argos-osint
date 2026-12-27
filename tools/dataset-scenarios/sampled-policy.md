# Dataset Studio sampled policy lifecycle

The **Dataset scenario qualification** workflow writes a versioned artifact for
each run, including failed qualification screens. Check `frozen_seeds_qualified` in
`qualification.json`. Only the complete frozen five-seed protocol can produce
the root `candidate.json`; per-seed research receipts alone are not promotion evidence. Neither
a workflow run nor merging code installs weights on a workstation.

See the [Dataset Intelligence guide](../../docs/wiki/code/dataset-analysis.md) for companion execution and [product readiness](../../docs/wiki/concepts/product-readiness.md) for end-to-end qualification.

## Reviewed candidate

The [v2 checkpoint](checkpoints/sampled-v2/candidate.json) is available for
operator testing in this repository. Use its [qualification report](checkpoints/sampled-v2/qualification.json)
for the expected digest. The packaged default remains v1. This v2 run selected
90 change investigations and 957 link reviews, with 8,953 abstentions and no
unsupported choices across 10,000 synthetic test cases. Only 1,055 had a
supported proposal. This is a rerun of a fixed benchmark after iteration on
the training and calibration partitions. It does not measure novel tasks.

Both policies deferred on all seven eligible tables in the [real comparison](checkpoints/sampled-v2/real.json).
On a separate 48,000-row delivery regression, the v2 policy deferred where
v1 selected a verified change. Keep the existing default until coverage
on independent tasks and regression fixtures is demonstrated.

## Compare bounded field alternatives offline

Run the same anonymous JSONL through both frozen checkpoints. Each line has
an integer `id`, unique `fields` and 257–48,000 string-array `rows` in source
order. Use a private working directory for the inputs.

```sh
"$trainer" compare-sampled-fields --input services/api-host/models/analysis-sampled.json \
  < "$work/tables.jsonl" > "$work/v1-comparison.jsonl"
"$trainer" compare-sampled-fields --input tools/dataset-scenarios/checkpoints/sampled-v2/candidate.json \
  < "$work/tables.jsonl" > "$work/v2-comparison.jsonl"
```

The `sampled-field-comparison-v1` report contains a model identity, table ID,
primary-only and expanded decisions, and a bounded candidate list. Field indices
are zero-based and follow the validated plan's canonical field order when
admitted, otherwise the original proposal order. The candidate `stage`
distinguishes plan rejection, missing observation, scorer rejection and
scores below or above the strict cutoff. No header or cell contents are exported. Each lens contributes at
most one primary and two alternatives. Change varies only the measure. Link
uses ranked pairs that passed the same evidence checks. Both arms share one
profile, sample, recipe validation and model. A null score indicates no
qualifying score, including invalid plans. A null decision means abstention.
Ties preserve primary order. Verification follows selection and cannot feed back
into either decision. The expanded arm has a larger scoring budget, so track
candidate counts separately from decision counts.

Use independent task labels to evaluate usefulness. An offline `verified` result
does not establish a correct publication, persistence or restart recovery.
This experiment cannot change runtime proposals, thresholds or installed weights.

### Audit selection and fallback

After frozen qualification, `sealed_panel_report.py` runs the Rust comparison
with `--audit-selection` on 2,000 synthetic unseen-domain tables and 40 controls
ineligible for Change and Link. This mode freezes both choices before verifying
all admitted plans. The default command still verifies only winners.

The `sealed-panel-comparison.json` summary and `sealed-panel-episodes.jsonl`
records separate plan counts, verifier passes, cases verified on the intended
roles, per-lens winners above cutoff and the final choice. The offline
`k3_link_floor` arm retains every K1 Entity Link choice, including any that later
fail verification, and otherwise uses K3. It uses neither task labels nor
verification outcomes to choose. Compare the same rows against K1 to measure
additional coverage at a fixed minimum Link count.

The `embedded` section replays the shared Embedded selector at both original
budgets and records its actual producer. A sampled abstention can still yield a
deterministic plan. Only Change and Link have task labels here. Other lenses
are counted separately as ungraded, including on controls. This synthetic
audit leaves installed policies unchanged and cannot qualify real tasks.

## Train and verify offline

Use the repository toolchain, Python 3.12 and NumPy 2.3.5. From the repository
root, choose a fresh working directory. The two commands take several minutes.

```sh
python3 scripts/agent_cargo.py build --locked --release -p bbk-trainer
trainer=target/agents/release/bbk-trainer
work=$(mktemp -d)
python3 -B tools/dataset-scenarios/encode_policy.py --trainer "$trainer" \
  --output "$work/cases.jsonl" --workers 4 --admission-report "$work/admission.json"
OPENBLAS_NUM_THREADS=1 python3 -B tools/dataset-scenarios/train_policy.py \
  --trainer "$trainer" --cases "$work/cases.jsonl" --out "$work/policy" \
  --admission-report "$work/admission.json"
```

- The encoder regenerates all 100,000 synthetic schemas. Each retains its
  original split. Row counts are clamped to 257–4,097 for this exercise so
  every case takes the sampled route and each worker handles one bounded table.
  The normal CSV generator still supports larger stress tests.
- Rust profiles the values, proposes validated fields and runs the actual
  analysis, verification and publication stages offline. The Python grader
  requires a verified output on the intended roles. A weekly comparison also
  needs adjacent periods with at least two rows each. A link review needs
  repeated pairs in the key. Labels measure support for these two investigations,
  not the correctness of every numeric output or a person's identity.
- A case can produce zero, one or two proposals. Only proposed examples in
  the 80,000 training cases contribute gradients. A missing proposal counts
  as a deferral during evaluation. With no admitted observation the scorer receives
  no call; this is not a low learned confidence decision. Training metrics exclude rule and finding fallbacks and checkpoint
  registry recovery. The separate post-qualification audit covers first-choice
  rule selection only. Names, seeds, questions, answer keys and
  split identifiers are excluded from model features.
- Each optimizer arm uses 400 deterministic updates with 2,048 examples per step.
  The four arms cross constant/cosine learning-rate schedule with Adam/AdamW.
  Each seed and arm share initialization and balanced class/lens draws. This
  increases total fit work to 1,600 updates per seed; do not describe the selected
  model as a matched total search-budget improvement over a single fit.
  Each batch balances the two lenses and positive and negative examples.
  During fitting only, a measure with the same repeated value partition as
  another numeric column receives a negative target. This discourages guessing
  between equivalent measurements. Calibration and scoring retain the original
  answer key and continue to count these cases in coverage.
  The 10,000 calibration cases compare fixed, moderate-tail and tail safety
  margins. A deterministic case-ID hash creates two calibration halves;
  threshold transfer is measured in both directions without splitting one
  case's proposals. The optimizer and margin are selected solely on calibration,
  preferring safe cross-transfer and worst-lens coverage, then refitting the
  final cutoff on the entire calibration set. The cutoff array stores change
  first, then link review. The `calibration-ablation.json` receipt retains every
  arm; weights and cutoffs are frozen in `research.json` before test scoring.
- Promotion requires zero unsupported choices in calibration transfers and full
  test, ten or more useful choices per lens, at least 70% coverage of cases
  with a useful proposal **and** at least 70% for each lens individually,
  cutoffs at most 20 and both positive and negative probes for each lens.
  All five predeclared fitting seeds must pass; seed 42 is the fixed primary.
  The admission receipt reconciles oracle opportunities, role-matched encoded
  proposals, role-matched verified proposals and selected useful proposals.
  Missing admission, verification failure and ranking/abstention losses are
  separate and conditional recall is not end-to-end oracle recall. Rust verifies
  inference parity and replays the test partition against the recorded corpus
  SHA-256 and decision counts before the candidate is published.
- Run the [reserved real evaluation](../dataset-evaluation/sampled-evaluation.md)
  separately. Reviewing its results never changes the weights or cutoff.

The v2 model adds eight aggregate features to the existing sample statistics.
Link features measure similarity of average field widths, the weaker of the two
directional agreement rates, repeated pair coverage and one-to-one consistency.
Change features measure both directions of agreement between groups and measures,
repeated pair coverage and whether another numeric feature has the same repeated
partition. Agreement is the fraction of co-present rows predicted by the most
common counterpart for each value. These features describe associations, not
causal effects. The v1 model continues to receive the original inputs.

## Install or recover on an Embedded workstation

Keep the compiled model as the default until a candidate has been reviewed.
Obtain the expected `candidate_sha256` from the trusted qualification report
for that revision. A digest identifies the reviewed bytes. It does not
authenticate an untrusted publisher. Set `state` to the existing private
Embedded state root and `policy` to the extracted artifact directory.

```sh
python3 scripts/fleetworks_policy.py --state-root "$state" install "$policy/candidate.json" \
  --trainer "$trainer" --sha256 "$expected_sha256"
python3 scripts/fleetworks_policy.py --state-root "$state" status
```

The CLI validates the candidate using the Rust loader, stores a digest-named
file in `models/sampled`, then atomically replaces `registry.json`. Status
reports the selection on disk. Restart Embedded to load it. After profiling
a CSV with more than 256 records, choose **Start exploration**. **Run details
→ Policy** shows `deep-sets-sample-v2:<digest>` (v1 for older weights) for a learned choice.
A rule or finding can also select the investigation. A malformed sampled
installation falls back to the bundled weights. An invalid separate
`models/analysis-deep-sets.json` override disables learned ranking.

Use one recovery command, then restart Embedded. Rollback swaps the active
and previous IDs. Bundled restores both pointers to the packaged default.

```sh
python3 scripts/fleetworks_policy.py --state-root "$state" rollback
python3 scripts/fleetworks_policy.py --state-root "$state" bundled
```

This registry manages sampled Dataset Studio weights. BBK checkpoints,
the complete-profile override and Assistant packs retain their own loaders.
