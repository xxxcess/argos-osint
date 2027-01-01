# Fleetworks Data Vision for Workstation

The local Sentinel adapter in [data_vision.rs](../../crates/argos-osint-core/src/analysis/data_vision.rs)
executes the same five bundled scripts as this offline comparison. The existing
`nlp` feature supplies QuickJS. Inputs are authorized typed arrays passed as
JSON arguments. There is no network, shell, persistent feedback or automatic
policy update. Results are inferred leads with source references. The detector
digest identifies the bundled program. Replay establishes reproducibility.

## Reproduce

From the repository root with Node at the repository version:

```sh
node tools/workstation-data-vision/train.cjs --check
node tools/workstation-data-vision/benchmark.cjs > vision-results.json
python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded,nlp --lib analysis::data_vision
```

The first command refits only the synthetic spatial encoders. Without
`--check` it writes an updated spatial script to stdout for inspection.
The second runs decision contracts, two panels per method and a descriptive
Palmer penguins check using four fields. The public snapshot is excluded from
training. It is a known example and cannot qualify predictive accuracy.
The third command exercises the actual core adapter and scan replay. It also cross-checks
three projection decisions and six ordered sets of Sentinel example IDs against
the Rust implementations on identical numeric fixtures.

## What the experiment measures

These are small adaptations of the methods, trained from scratch where needed.
There are no third-party checkpoints. For each of five tasks, each condition
has 84 positive and 84 negative tables of 384 rows (seeds 11, 37, 89). All
methods on a task get the same cases. Stress uses separate seeds, weaker effects
or harder controls. Measure table accuracy, recall and false alerts within a
task. Gained and lost count changes relative to that task's reference. In the
row task these count exact planted IDs, so table detections alone get no
localization credit. Also report total returned row citations. Results across
tasks have different meanings. Shared cases and generator families preclude
treating all observations as independent real-world evidence.

The comparison uses numeric ports in [reference.js](reference.js) at
[the starting revision](https://github.com/xxxcess/argos-osint/tree/37a7986c5201723a6381448e1f31cdb834a746dc/crates/argos-osint-core/src/analysis).
These measure the named calculations on complete numeric inputs. They do not
time Rust ingestion, the full planner, rendering or the packaged app. Nexus
and Ensemble expose descriptive values. Their experimental 95th-percentile
cutoffs use 100 independent null cases (seed 9127). Pulse is a forecasting
gate, so a positive result on autocorrelated noise can be correct for Pulse
while being false for motif detection. Sentinel here means its autoencoder
on six fields in precomputed split order, excluding the separate Tukey table.
Row scores include fitting on 60%, calibration on half the remainder and
screening the final rows. A failed fit is a negative decision.

Each method runs in its own Node process. Ten warmups precede each timed
panel. Mean and nearest-rank p95 use elapsed milliseconds per table including
each method's local fit. Process peak RSS in KiB includes Node, fixtures,
reference decisions and both conditions. It cannot isolate the memory of
the detector. The offline spatial training cost is excluded. Neither native
latency nor power consumption follows from these timings.

## Methods and limits

- **Spatial** uses 8×8 and 12×12 count maps, log compression and three shared
  3×3 filters with pooled features per encoder. Training uses 600 synthetic
  tables, nine passes and separate objectives. Density CNN learns dependence.
  The ScagCNN variant predicts four shape diagnostics. Masked reconstruction
  learns features without labels, then uses labeled centroids. The ScatterNet
  variant uses a contrastive pair loss and synthetic families in place of human
  ratings. The last two test families (wave and staircase) are absent from
  training. Spectrum's two-field 80% PCA threshold is equivalent to |r| ≥ 0.6.
  The combined scan chooses one pair on the first half, requires two votes and
  checks dependence using fixed bins against 99 permutations on the second
  half. This relies on exchangeable rows. It does not confirm a shape label.
- **Time** compares Pulse's two-window persistence gate to MiniROCKET with 84
  kernels and a shuffled-order contrast, plus a z-normalized matrix profile
  over up to 256 nonoverlapping-match candidate starts of length 24.
  Regular sinusoids face time shuffles. Stress compares a repeated noisy
  random motif to an autoregressive process. After seeing standalone errors,
  the combined rule requires either corroborating order features or a third
  disjoint occurrence. Its stress result is exploratory, not independent
  confirmation.
- **Relations** compare Nexus four-hop reach on the capped shared-attribute
  preview with two-layer mean GraphSAGE, distinct numeric endpoint domains,
  context-only aggregation and a fitted diagonal link scorer. Compare four
  communities to random endpoint pairs. Stress rewires 30% of edges.
  The heuristic can abstain when unique or held-out links are scarce.
- **Subgroups** compare the Ensemble group mean range with exceptional model
  mining. Select a category and correlation contrast on one half, check its
  sign and magnitude on the other. Signals reverse one group's slope without
  changing its population mean. Stress adds measurement noise.
- **Layouts** compare DeepInsight-style kernel PCA and IGTD distance-rank
  swaps with a common local ridge filter on four-neighbor pixels. Controls
  use raw field order or every other field in the same filter. Two latent
  measurements drive six fields. One review row breaks a relationship.
  Stress adds noise and randomizes column order. These tiny images do not
  establish effectiveness on wide tables. Native leads require a shared ID
  in both ranked lists.

Keep unconfirmed, weak and unsupported hypotheses out of automated decisions.
There is no learned switching, new model activation service or change to the
other Fleetworks products.

## Recorded run

[Results and decision counts](comparison.json) cover the initial V8 run.
The four-neighbor layouts beat the Sentinel control on planted changes,
but predicting each field from all five others located more changes.
GraphSAGE and MiniROCKET missed every positive on their respective harder
panels. Neither should be relied on alone. The spatial scan picked flipper
length and mass on the Palmer example, while the density CNN alone ranked
bill depth and mass first. The two selectors answer different questions.
