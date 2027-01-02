# Does a compact observer improve selective planning?

## Protocol fixed before evaluation

Keep the frozen BBK Investigator, recurrent history, score function, legal
actions, planner price of 0.01 and Infil STOP safeguard. Change only the
decision to run the continuation head. Compare eight policies on the same
synthetic episodes. The incumbent uses its original router. Direct never
plans. Always plans on every turn when continuation can matter. Refit uses
the full incumbent descriptor on the new training fold. Snapshot uses four
public cues. Change adds evidence movement. Observer also uses prediction
error. Transfer uses the frozen six-cue weights learned on the other lab
with the same fit seed. Every policy still uses its own domain's Investigator.

Observer cues in order are the best visible probe probability, ambiguity
(one minus the gap to the runner-up), remaining budget fraction, pending
arrival fraction, absolute change in best probability since the previous
turn, and absolute error of the preceding probe's predicted probability
against its verified hit. The last cue resets after WAIT. Missing initial
history contributes zero. Compression applies only to planner routing.
The recurrent model and the candidates remain intact.

On a dedicated training fold at seed +3000 (48 scenarios per family),
visit every eligible state on the incumbent trajectory. Replay each episode
from the beginning with just this planner decision inverted, then resume the
incumbent. Verify identical preceding receipts, pre-action routing inputs
and opposite planner decisions. Use the difference in final utility of
planning versus direct action, including zero differences. Fit each gate
with ridge penalty 2 except on its unpenalized intercept. Freeze before
testing. No online label updates.

Primary outcome is change in mean episode utility versus incumbent.
Secondary outcomes include F1, recall, exact sessions, false probes, planner
calls, and CPU including monitoring. Rotate arm order. Use single-threaded
CPU, 20 scenarios per family per panel and fit, three fits (80121–80123),
two new held-out panels at +3100 and +3200 (degraded). Test for overlap
with earlier lab populations. Keep replay logging outside timed runs.

## What changed

The six-cue observer ran the planner less often, with no reliable improvement
in utility. The four-cue snapshot had higher pooled utility with fewer calls
than the observer in both labs. Adding surprise to the five-cue policy
reduced mean utility by 0.0006 in Kingdoms and 0.0024 in Infil. The data
leave room for small effects in either direction. Keep the incumbent.

There were 1,440 synthetic scenarios, with 360 in each lab and panel.
All eight policies ran independently on each scenario. All incumbent
receipts, planner decisions and utilities matched the repository runner.
Each row below pools 720 episodes. Fresh and degraded columns report mean
utility on the two panels. F1 and recall aggregate over verified probes
and targets. Exact is the fraction of episodes finding every target with
no false probes. Calls count actual continuation head invocations.
CPU columns are end-to-end episode milliseconds from the single-threaded
runner, including the simulator and any monitoring.

| Kingdoms | Fresh | Degraded | Pooled | F1 | Recall | Exact | Calls | CPU p50 / p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Incumbent | 1.7396 | 1.5736 | 1.6566 | .6447 | .8593 | .1028 | 707 | 3.235 / 6.773 |
| Direct | 1.7423 | 1.5796 | 1.6609 | .6458 | .8612 | .1014 | 0 | 2.890 / 5.979 |
| Always | 1.7042 | 1.5311 | 1.6176 | .5988 | .8794 | .0458 | 2,870 | 4.019 / 7.874 |
| Refit | 1.7399 | 1.5740 | 1.6570 | .6450 | .8593 | .1028 | 711 | 3.188 / 6.526 |
| Snapshot | 1.7423 | 1.5831 | 1.6627 | .6464 | .8618 | .1028 | 438 | 3.074 / 6.357 |
| Change | 1.7419 | 1.5799 | 1.6609 | .6458 | .8612 | .1028 | 461 | 3.106 / 6.502 |
| Observer | 1.7459 | 1.5748 | 1.6604 | .6453 | .8612 | .1028 | 534 | 3.178 / 6.595 |
| Transfer | 1.7384 | 1.5666 | 1.6525 | .6389 | .8631 | .0889 | 218 | 3.138 / 6.561 |

| Infil | Fresh | Degraded | Pooled | F1 | Recall | Exact | Calls | CPU p50 / p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Incumbent | 1.9481 | 1.7132 | 1.8306 | .6537 | .8609 | .0486 | 1,087 | 3.494 / 6.083 |
| Direct | 1.9420 | 1.6937 | 1.8178 | .6675 | .8576 | .0722 | 0 | 3.043 / 5.538 |
| Always | 1.9277 | 1.7314 | 1.8296 | .6169 | .8587 | .0319 | 2,887 | 3.815 / 6.770 |
| Refit | 1.9711 | 1.7373 | 1.8542 | .6393 | .8636 | .0500 | 1,004 | 3.409 / 6.495 |
| Snapshot | 1.9371 | 1.7151 | 1.8261 | .6627 | .8598 | .0625 | 315 | 3.282 / 5.970 |
| Change | 1.9344 | 1.7136 | 1.8240 | .6593 | .8587 | .0625 | 366 | 3.255 / 5.919 |
| Observer | 1.9336 | 1.7096 | 1.8216 | .6583 | .8582 | .0625 | 452 | 3.345 / 6.270 |
| Transfer | 1.9425 | 1.6973 | 1.8199 | .6654 | .8582 | .0681 | 650 | 3.383 / 6.280 |

Fewer planner calls translated to modest median CPU changes. Infil observer
p95 rose. Every policy computes the same public routing inputs for the
safeguard and comparison. The compact gates consume a subset plus temporal
features. No claim about compressing the base network or its memory follows
from this test. CPU timings are descriptive for this shared host.

Infil's full refit gained 16.96 utility points across 720 episodes relative
to the incumbent. It found five extra hits, made 119 more false probes
(−16.66) and waited 159 fewer times (+28.62). The simulator charges a wait
0.18 and a false probe 0.14. This reward choice helps explain why utility
rose while precision fell. The six-cue observer found five fewer hits,
made 44 fewer false probes and waited 45 extra times.

The observer changed utility versus the incumbent on only 15 Kingdoms
episodes (7 better, 8 worse) and 165 Infil episodes (76 better, 89 worse).
Fit-level deltas were +.0048, +.0072, −.0006 and −.0057, −.0230, +.0016
respectively. Supplemental paired 95% percentile intervals use 4,000
resamples of complete episodes within fit, panel and family. They condition
on the three fits and have no multiplicity correction. The observer versus
incumbent intervals were [−.0026, +.0111] and [−.0272, +.0095].
Infil full refit versus incumbent was [+.0053, +.0415]. Transfer versus
local observer intervals included zero in both labs.

## When did extra work help?

Training used 6,460 paired interventions across 1,728 training scenarios.
The fitted gates also faced a separate diagnostic fold at +3300, with
24 cases per family in the training namespace and no updates. At each
eligible state along the incumbent trajectory, the two branches differ
only in the current planner call, then both resume incumbent routing.
A helpful call increases final utility compared with direct action, a
harmful call decreases it, and a missed opportunity skips a helpful call.

| Lab | Gate | Eligible | Calls | Helpful | Tied | Harmful | Missed |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Kingdoms | Always | 1,536 | 1,536 | 23 | 1,311 | 202 | 0 |
| Kingdoms | Incumbent | 1,536 | 301 | 2 | 299 | 0 | 21 |
| Kingdoms | Observer | 1,536 | 261 | 1 | 258 | 2 | 22 |
| Infil | Always | 1,681 | 1,681 | 174 | 1,354 | 153 | 0 |
| Infil | Incumbent | 1,681 | 495 | 38 | 415 | 42 | 136 |
| Infil | Observer | 1,681 | 170 | 23 | 131 | 16 | 151 |
| Infil | Refit | 1,681 | 377 | 75 | 287 | 15 | 99 |

In Kingdoms most extra calls made no difference. In Infil the full refit
captured more of the valuable decisions. Counts alone ignore gain size.
These interventions share trajectories and estimate single changes under
the incumbent. The operational comparison above lets each policy generate
its own future states. Neither result establishes efficacy on real data.

## Reproduce

From the repository root in the layered labs Python environment, run the
following with NumPy and CPU PyTorch. The optional cache restores the frozen
investigator and router for each fit. Omit both cache arguments to refit.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
export PYTHONPATH="$PWD/tools/layered:${PYTHONPATH:-}"
out=.agent-scratch/cognition-labs
python tools/layered/cognition_labs_test.py -v
python tools/layered/cognition_labs.py "$out" --cache .agent-scratch/parallel-labs
python tools/layered/cognition_labs_diagnostic.py "$out" --cache .agent-scratch/parallel-labs
```

The primary runner writes `interventions.jsonl.gz`, `gates.json`,
`episodes.jsonl.gz`, `summary.json` and `trace.json`. The 4,320 traces replay
incumbent, observer and transferred gates separately from the timed runs.
Each step lists the visible cues, planner decision, predicted gain when
scored, chosen probe probability if applicable, action (−1 STOP, 10 WAIT),
verified receipt and cumulative utility. The diagnostic runner writes
`diagnostic.jsonl.gz`, `diagnostic.json` and `intervals.json`.
