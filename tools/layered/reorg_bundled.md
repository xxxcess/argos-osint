# Should a packaged decision override its default connections?

**Keep the packaged defaults.** Selective routing left every Studio choice
unchanged. Vigil accepted 18 more decisions on 3,456 generated cases while
missing seven more required actions. The fixed related-observation filter
deserves further testing. It improved both totals on this panel, but 13 cases
that previously received an action became misses.

These are single-decision studies. Each table or encoded observation starts
from the bundled policy. There is no previous graph, invented history or
transition between unrelated examples. The gate can override the default
once. The model files, admission rules, eligibility masks and action threshold
stay fixed. No packaged application or live monitoring session was changed.

## What the selector learned

We reused the [earlier topology controls](topology.md) and refit both gates on
the same fresh training examples. Each alternative gets a ridge regression
with unit regularization, including the intercept. The prior gate predicts
its change in correctness relative to the default and chooses the largest
gain. An exact tie with the default keeps the default.

The selective gate charges **0.02 hit equivalents per override**. On Vigil it
also subtracts **four hit equivalents** from a training example when the
alternative waits on a required action where the default would act. Every
new miss counts, even if another case improved. These prices are experimental
assumptions fixed before evaluation. They are separate from measured CPU
cost. Predicted benefit must strictly exceed the price. Only observable
inputs enter the decision. Training grades are targets, and held-out grades
are reserved for scoring.

A switch is a nondefault route assignment. Fixed nondefault controls count
each assignment even if the input ends up identical. A change means a different
selected candidate or action. Net utility sums the change in hits, less
the override charge and the new-miss penalty. A policy with the same action
on every row can still cost more to run.

## Dataset Studio

We replayed the bundled sampled model through the Rust field audit. Training
used sealed generator indices 81,000–81,799 and testing used 83,000–83,799.
Both budgets used the same tables. Each policy saw only the admitted
candidates for its budget. The default had to match the Rust candidate ID,
including abstention, on every table.

The shared alternative averages scores across candidates with overlapping
fields. Mixed adds another copy of the candidate's own score. Both gates
observe candidate count, top score, top-two gap and score dispersion.
With fewer than two candidates the default wins immediately. A hit requires
verification and the expected field roles. Neither the verification result
nor the expected roles enter the gate.

Only 40 training tables had a primary alternative, and none distinguished
graph correctness. Expanded search had 126 such tables and five informative
contrasts. There were 33 primary and 107 expanded alternatives on the test
panel. No selected candidate failed verification.

| Budget and policy | Hits | Wrong roles | Abstain | Switches | Changed | Net utility | p95 CPU, µs |
|---|---:|---:|---:|---:|---:|---:|---:|
| Primary bundled | 85 | 68 | 647 | 0 | 0 | 0 | 1.45 |
| Primary shared | 85 | 68 | 647 | 33 | 0 | −0.66 | 1.67 |
| Primary mixed | 85 | 68 | 647 | 33 | 0 | −0.66 | 1.79 |
| Primary prior learned | 85 | 68 | 647 | 0 | 0 | 0 | 1.89 |
| Primary selective | 85 | 68 | 647 | 0 | 0 | 0 | 1.62 |
| Expanded bundled | 82 | 95 | 623 | 0 | 0 | 0 | 1.69 |
| Expanded shared | 85 | 92 | 623 | 107 | 57 | +0.86 | 17.65 |
| Expanded mixed | 82 | 95 | 623 | 107 | 0 | −2.14 | 17.14 |
| Expanded prior learned | 82 | 95 | 623 | 31 | 3 | −0.62 | 30.72 |
| Expanded selective | 82 | 95 | 623 | 2 | 0 | −0.04 | 26.10 |

The expanded shared gain came from four fixes and one loss. The two-sided
paired sign test gives p = 0.375 on these five differences. The panel offers
little evidence that the gain would repeat. Selective routing did reduce
expanded overrides from 31 to two, but still paid for scoring the alternatives.

All policies abstained on all **seven public snapshots** under both budgets.
The checked snapshots were airports, carbon, gdp, penguins, population, weather
and wti. They provide an admission check only. They have no synthetic role
truth and carry no correctness grade.

## Vigil

We used the open challenge generator with seed 782101 for training and 782102
for testing. Each panel has eight strata of 400 cases plus 256 singleton
contract cases. The encoder keeps its original temporal and retention bounds.
Related keeps focus and retained rows sharing host, IP, digest or subject.
Current keeps only focus. Filtered slots stay empty. The gates see retained
row counts and counts of matching cues. The selective gate skips forced
actions and masks that would leave the original context unchanged. All
methods use the original eligibility mask and v1 threshold of 0.5.

Accepted means an action in the desired set, including acceptable ambiguous
answers and contract cases. A miss is a wait on one of the 1,800 unambiguous
required actions. An unnecessary action is a non-wait on one of 1,100
unambiguous wait cases. Each policy passed all 256 singleton checks and
produced zero unsupported actions.

| Policy | Accepted | Missed | Unnecessary | Switches | Changed | New misses | Recovered | Net utility | p95 CPU, ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Bundled | 2,867 | 115 | 4 | 0 | 0 | 0 | 0 | 0 | 0.333 |
| Related | 2,886 | 106 | 0 | 3,456 | 90 | 13 | 22 | −102.12 | 0.569 |
| Current | 1,756 | 300 | 200 | 3,456 | 1,366 | 207 | 22 | −2,008.12 | 0.539 |
| Prior learned | 2,899 | 125 | 0 | 2,770 | 63 | 19 | 9 | −99.40 | 0.349 |
| Selective | 2,885 | 122 | 4 | 341 | 37 | 12 | 5 | −36.82 | 0.386 |

Selective routing kept the original context on 3,115 cases, selected related
on 127 and focus only on 214. Its 37 action changes included 24 fixes and six
lost hits. Seven changed actions left correctness unchanged. The miss penalty
reduced the number of new misses compared with the prior learner, but it
provided no per-case guarantee. A useful next test would isolate which
retained observations the related filter removes on those 13 newly missed cases.

## Validation and limits

The earlier harness, rerun with only the fresh panel IDs and seeds changed,
matched all control grades, switches, output changes and refitted weights.
One-case Vigil predictions matched batch results. A second evaluation of
both selectors reproduced all non-timing results. Timings above are the first
run on a shared Linux CPU, using single-thread process settings, 40 warm-ups
and one timed decision per case. Studio measures only the Python reranking
step after Rust generates and verifies candidates. Vigil includes filtering
and inference after encoding. Selective p95 was 21.53 µs for expanded Studio
and 0.393 ms for Vigil on repeat. The measurements do not establish an
end-to-end application speedup.

Only one fresh training and test split was used per domain. Generator
templates recur, and the same evaluation repeated is a reproducibility check.
The sign tests in the JSON describe paired correctness changes without
multiplicity correction. They cannot establish production reliability.

## Reproduction

Run from the repository root with NumPy and the existing release
`bbk-trainer` binary from the [parallel study](parallel.md). Use separate
processes for the two domains because their scenario modules share a name.
Raw candidate audits belong in local scratch. The compact decision reports
include the model and trainer digests, weights, route counts and timing.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 RAYON_NUM_THREADS=1
export PYTHONDONTWRITEBYTECODE=1
p=tools/layered
out=.agent-scratch/reorg-bundled
mkdir -p "$out"
python3 "$p/reorg_bundled_tests.py"
python3 "$p/reorg_bundled_inputs.py" "$trainer" > "$out/studio-inputs.json"
python3 "$p/reorg_bundled.py" studio --inputs "$out/studio-inputs.json" > "$out/studio.json"
python3 "$p/reorg_bundled.py" vigil > "$out/vigil.json"
```
