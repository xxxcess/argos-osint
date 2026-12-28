# Offline adaptive review candidates

This lab fits two independent 8 → 16 ReLU → 7 PyTorch CPU models. It reads
the repository's synthetic table and Vigil replay generators. It never reads
local monitoring history or user tables. The output is **unqualified**.
It carries no authority to collect data, publish findings or activate weights.

Use the workflow environment with CPU torch and NumPy from the repository root.

```sh
python3 -m unittest discover -s tools/adaptive
python3 tools/adaptive/train.py --source "$(git rev-parse HEAD)" --output .agent-scratch/adaptive-run
```

Use an empty output directory. The manifest locks the JSON tensors, reference
vectors and evaluation reports by length and SHA-256. Set `--require-qualified`
for a release gate. It writes rejection evidence before failing. These hashes
protect integrity only when pinned by a trusted workflow or release signature.

## Protocol

Workstation profiles at most 16 visible rows per table, enumerates at most 12
typed comparisons and independently recomputes each candidate on all generated
rows. A useful probe requires at least eight values, two supported groups or
repeated pairs, and normalized contrast or repetition of at least 0.10.
Time probes split at the median timestamp without dividing tied observations.
The panel keeps each table in its generator's domain partition.

Vigil uses the generator's eligible action mask, last 32 observations in one
hour and both event-time and arrival-ID bounds. It checks retained equal keys,
retry intervals, shared file/request hosts, changed application snapshots and
same-interface rates. The model never sees scenario names, desired actions,
raw identifiers or warning labels. These are synthetic check outcomes. The
lab does not label incidents, infer transfers or measure detector accuracy.
The original held-out replay partition is a regression set because it was
previously examined.

Inputs in model order are support capped at 16, missing fraction or gap flag,
absolute contrast or matching share, same-key history capped at eight, cost
divided by four, relationship and temporal indicators, and profile coverage
or retained history share. These fractions describe lab observations only.
Seven independent logits rank candidates, suggest STOP or WAIT and score Atlas,
Pulse, Frontier and Synthesis. The native loader must use the exported order,
row-major output-by-input weights and f32 biases. Reference cases include
zero, all-one, one-hot and held-out inputs. Values are scores, not probabilities.

Five seeds per domain compare the full network and two input ablations with
fixed optimizer steps (300 AdamW steps with cosine decay and final-60-step SWA
over mini-batches of complete panels, combining balanced per-head BCE with a
knapsack `log(work)` logit offset on the rank head, within-panel cost-density
pairwise ranking loss, and smooth panel-max recipe ranking loss; the exported
8 → 16 ReLU → 7 f32 ABI is unchanged). The calibration partition selects the
full-model seed by verified hits per four-unit budget with fixed seed order
breaking ties. Held-out reports retain every seed, per-family counters, three
matched controls and paired episode bootstrap intervals. A false stop means a
STOP with at least one useful check still unexamined. First-useful work and
recall omit undefined episodes. Recipe nDCG compares two distinct slots per
panel, with proxy relevance equal to the number of verified checks supporting
each recipe. This separate offline ranking exercise uses the full checked pool
regardless of search order.

Real independent datasets, native replay and incumbent comparisons, calibrated
decision thresholds, expert labels and blinded visual review, native parity,
platform costs and release signing remain pending. The output cannot pass
promotion even if synthetic paired results beat every simple control.

Only after model selection, the Workstation report includes a separate regression
panel on all eight evaluation-only snapshots under `tools/dataset-evaluation`.
It verifies each source hash, schema and row count and retains credits and license
metadata. This panel uses lab probes, independent of the production sampled
policy's eligibility. It does not constitute a new blind or production benchmark.

## CPU verification and use

The adaptive workflow trains on Linux and replays both components on Linux
x86_64, Intel Mac and Apple Silicon. A verification build pins the source in
`FLEETWORKS_ADAPTIVE_SOURCE` and the workflow manifest digest in
`FLEETWORKS_ADAPTIVE_SHA256` at compilation. The test places the locked
directory named `adaptive` beside the executable. Both components must pass
before either is visible. The loader accepts only the unqualified shadow
schema, validates the complete artifact set and compares all seven f32 logits
with exported reference vectors. It never downloads or writes a pack.
Production builds without these pins continue with deterministic Frontier.

Use Computer settings to check availability and Frontier to opt into scoring
for the current review. The receipt shows raw scores, elapsed time and model
digest. Disable shadow to stop scoring. The incumbent policies remain in place
throughout. Loading the pack does not establish that any review was scored.
This verification path does not stage a signed Venture update.

## Stopping regression

The raw arm retains the original per-candidate STOP and WAIT policy. The
guarded arm requires all affordable remaining checks to favor deferral and
have negative rank logits beyond the same margin. A nonzero observed
contrast or matching history vetoes deferral. Fit the margin on calibration
only, taking the smallest tested value with no premature STOP or WAIT there.
If none qualifies, spend the remaining legal budget. The selected model
weights stay fixed. Compare both arms against the same ranking with no
deferral, including work, coverage and early WAIT counts. These reused
evaluation families are regression evidence. The rule does not control
live monitoring or change operator consent.

### Independent ranking and stopping

After seed selection, fit a separate ridge logistic rank on the same training
features. Fit a positive affine adjustment on calibration logits, retaining
it only if it reduces calibration Brier loss. Compare the shared rank, the
independent rank and its sigmoid divided by work. Each uses its own calibrated
deferral margin. Exclude variants that increase mean calibration work, then
maximize hits per budget and minimize work. Exact ties retain the shared head.
The work constraint was introduced after inspecting regression results.
Treat these comparisons as exploratory. The eight snapshots stay evaluation only.

The native shadow loader checks the selected head and margin against the
pinned report. Cost changes ordering only. The raw rank and independent STOP
and WAIT logits still have to agree across the candidate set. Observed
contrast or matching history vetoes deferral. Truncated sets return partial
review. The suggestion is informational and never suppresses warnings.
