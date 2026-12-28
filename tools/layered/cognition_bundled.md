# When should Fleetworks show a competing hypothesis?

**Keep the packaged decision. Test optional review first in Vigil.** A small
model picked 603 sessions for review. A second option contained a correct
answer on 237 additional sessions, 96% of the 248 available by reviewing all
3,200 eligible sessions. But on 298 reviews the original answer was correct
and the alternative was wrong. Automatically replacing every flagged answer
would have lost 61 hits. The benefit depends on a reviewer distinguishing
those cases. We have no measurements of reviewer accuracy or effort.

## Paired experiment

Each row keeps the v1 decision. The challenger is the highest-scoring
eligible option with a different ID, using original order for ties. Vigil
keeps its 0.5 action threshold and legal mask. When thresholding forces
a wait despite another score leader, that leader is the challenger.
Studio retains its own candidate admission rules per budget and verifies
every top ID against the Rust replay. No challenger is available for an
abstention or a single legal option. Each input stands alone.

Two gates use only evidence available at decision time. Each was calibrated
separately on training examples with an alternative.

- **Gap** shows a challenger if the difference between the two largest
  legal scores is at or below the training 20th percentile.
- **Learned** uses ridge regression with unit penalty on all coefficients,
  including the intercept. Inputs are option count, highest score, gap and
  whether the packaged decision differs from the score leader. The target
  is one when the original is wrong and the alternative acceptable. Reveal
  requires predicted gain above both zero and its training 80th percentile.
  A training set with no extra hits disables this gate.

Held-out labels only grade the outputs. Neither gate spends an exact quota.
For each observed review count, a uniform control takes the same number
without replacement from the same eligible rows, using NumPy seed 2057.
The expected count averages over every such random subset. The JSON also
reports the exact hypergeometric upper tail conditional on that panel.
This compares review allocation within the observed population. It cannot
establish generalization to new task families.

## Held-out results

The packaged top choice remains fixed on every row. Coverage counts rows
where at least one displayed option is acceptable, including the original.
It sets a ceiling on what perfect review could achieve. The risk column
counts correct choices accompanied by a wrong recommendation. Random
columns give extra covered rows at the same review count.

| Task | Policy | Reviews | Extra covered | Total covered | Random draw | Random mean | At risk |
|---|---|---:|---:|---:|---:|---:|---:|
| Vigil | Packaged | 0 | 0 | 2,855 | — | — | 0 |
| Vigil | All | 3,200 | 248 | 3,103 | 248 | 248 | 2,299 |
| Vigil | Gap | 608 | 229 | 3,084 | 58 | 47.12 | 318 |
| Vigil | Learned | 603 | 237 | 3,092 | 57 | 46.73 | 298 |
| Studio primary | Packaged | 0 | 0 | 175 | — | — | 0 |
| Studio primary | All | 66 | 0 | 175 | 0 | 0 | 54 |
| Studio primary | Gap | 21 | 0 | 175 | 0 | 0 | 12 |
| Studio primary | Learned | 0 | 0 | 175 | 0 | 0 | 0 |
| Studio expanded | Packaged | 0 | 0 | 167 | — | — | 0 |
| Studio expanded | All | 228 | 13 | 180 | 13 | 13 | 66 |
| Studio expanded | Gap | 39 | 8 | 175 | 1 | 2.22 | 5 |
| Studio expanded | Learned | 47 | 4 | 171 | 1 | 2.68 | 1 |

**Vigil** used fresh challenge seeds 783101 for training and 783102 for
testing, each with 400 sessions per stratum plus 256 singleton contracts
(3,456 total). Of 3,200 training alternatives, 261 added coverage.
The held-out panel included 300 ambiguous sessions and 256 contracts,
all accepted by the original policy. The original made two unnecessary
actions, zero unsupported actions and missed 112 of 1,800 required actions.
Both gates offered the required action on 99 of those misses. **All 112
misses remain** because the review procedure executes no actions.

**Dataset Studio** used sealed generator indices 91,000–92,599 for training
and 94,000–95,599 for testing. The primary and expanded budgets used the same
1,600 test tables. Training yielded zero useful alternatives in 80 primary
opportunities and 14 in 227 expanded opportunities. Primary had 1,283
abstentions and 142 wrong-role choices on the test set. Expanded had 1,248
abstentions and 185 wrong-role choices. A verified candidate with the
expected roles counts as a hit. The gap policy on expanded matched primary
top-choice coverage only after including second options. Neither budget
admitted a candidate on any of the seven public snapshots. They remain
ungraded. Candidate generation deserves attention before adding review here.

## Measured cost and limits

CPU times in microseconds per input include rows where no option was shown.
Each cell gives median / p95. Review alone was measured directly from
available scores or logits, including a fresh masked probability calculation
in Vigil. The combined runs include the packaged decision and parity checks.
Studio times cover Python selection after Rust replay. Vigil includes forward
inference after encoding. No UI or human time is included.

| Task | Packaged | With gap | Gap alone | With learned | Learned alone |
|---|---:|---:|---:|---:|---:|
| Vigil | 350.33 / 670.70 | 406.52 / 794.89 | 19.16 / 54.57 | 413.03 / 780.56 | 22.20 / 67.88 |
| Studio primary | 0.78 / 1.74 | 1.05 / 3.07 | 0.75 / 1.28 | 0.88 / 1.84 | 0.57 / 0.64 |
| Studio expanded | 0.76 / 1.90 | 1.06 / 5.16 | 0.78 / 3.87 | 1.13 / 8.39 | 0.81 / 7.29 |

We used a shared Linux CPU, one thread, 40 warm-ups and one timed decision
per row. A repeat on the same inputs reproduced every decision statistic.
Vigil learned review alone measured 22.35 / 66.86 µs on repeat. Expanded
gap review alone measured 0.46 / 2.42 µs. Short timings vary with host load.
The one synthetic split per domain reuses generator templates. These
experiments establish neither field performance nor transfer across tasks.

## Reproduction

Use the existing release trainer from [the parallel study](parallel.md)
as `$trainer`. Run each domain separately from the repository root with
NumPy available. Keep raw replay records in scratch. The JSON reports
include model digests, parameters and paired counts.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 RAYON_NUM_THREADS=1
export PYTHONDONTWRITEBYTECODE=1
p=tools/layered
out=.agent-scratch/cognition-bundled
mkdir -p "$out"
python3 "$p/cognition_bundled_tests.py"
python3 "$p/cognition_bundled_inputs.py" "$trainer" > "$out/studio-inputs.json"
python3 "$p/cognition_bundled.py" studio --inputs "$out/studio-inputs.json" > "$out/studio.json"
python3 "$p/cognition_bundled.py" vigil > "$out/vigil.json"
```
