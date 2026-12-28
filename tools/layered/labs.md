# Kingdoms and Infil policy comparison

These are synthetic BBK research environments. Kingdoms exposes checks on a static table. Infil releases buffered, defensive activity summaries across a few turns. Both limit each episode to four, five or six actions. The simulator owns the hidden truth, candidate eligibility, budget and check receipts. This experiment uses no real user records or production checkpoints.

## Reproduction

From the repository root, with Python 3.12, NumPy 2.3.5 and CPU PyTorch 2.16.0 installed, run

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
python3 tools/layered/labs_test.py -v
python3 tools/layered/labs.py --output .agent-scratch/fix/labs/summary.json
```

The report records the runtime versions, fit and population fingerprints, sample decision receipts, ordered receipt hashes, per-seed metrics and paired differences. Timings depend on the host. No trained weights are activated or exported.

## Policy and controls

- `domain_cues` and `adaptive` run the existing [simulator controls](../bbk-trainer/neural/labs_scenarios.py), including each control's own stopping and waiting rule.
- `plain_null_aware` uses the repository's [calibrated probability model](../bbk-trainer/neural/lab_calibration.py) and [null-aware gate](../bbk-trainer/neural/lab_decisions.py). This provides a learned comparator alongside the simpler rules.
- `graph_gru` scores each visible check using a learned 16-channel encoder, a mean message from visible peers sharing the same group, the visible global context and a GRU over previously selected cues and receipts. The first decision starts from zero state. The training objective is binary cross-entropy over visible check outcomes and whether the episode has no targets. The latter controls the expected no-probe bonus. This arm greedily maximizes expected immediate utility, so a costly WAIT cannot beat STOP.
- `layered` uses the identical frozen encoder and adds a learned continuation value. Five iterations of offline fitted Q learning estimate expected future utility after a legal action. The regression target on a logged transition is the largest legal next-action value from the preceding iteration, with zero continuation at STOP and on the last action. Immediate rewards use the frozen supervised estimates and the simulator's utility weights. The training trajectories mix cue-guided actions with random probes and waits. Unobserved alternatives can suffer from extrapolation error.
- `utility_gate` reproduces the original selective policy. It uses the same graph and GRU as the preceding two arms. At each decision a 12-coefficient ridge model estimates the utility gain of calling the continuation head. Its inputs are remaining budget, pending share, public receipt fractions, the null estimate, strongest supervised score, top-two margin, total score mass, a pending-by-uncertainty interaction, two indicators and an intercept. It calls the head only when the expected gain exceeds 0.01 utility points and more than one turn remains. That price is a design choice fixed before the independent comparison. It does not change the evaluator's utility.
- `selective` adds an Infil-only safeguard to `utility_gate`. A proposed STOP can discard evidence that has yet to arrive. If another turn will remain after WAIT and the public queue reports pending work, take WAIT and reassess. Otherwise, give the strongest visible legal probe another chance when its supervised probability is at least 0.06. All other decisions pass through unchanged. Kingdoms uses the original gate.

On the separate training calibration split, each decision of the full planner is compared with skipping just that call, using the same prefix and the full planner thereafter. Identical actions give zero gain. Different actions require a separate rollout to measure the final utility difference. The router fits those gains by least squares with a ridge penalty of two on non-intercept terms. The router receives no private labels or planner predictions at inference. Its value estimates may drift when earlier decisions also skipped planning.

All four neural policies mask unavailable checks. The simulator validates actions and returns a receipt for the selected check alone. A prediction never counts as a confirmed hit. The decision traces use `-1` for STOP, `10` for WAIT and `0–9` for probe IDs. A false flag on STOP or WAIT denotes the absence of a hit.

## Protocol and metrics

Each of three fits (80121–80123) trains per domain on 64 cases per family. The calibrated control and router each use 16 calibration cases per family at seed +100. Each policy receives the same 48 cases per family in each of five panels. The original fresh (+200), degraded (+300) and previously independent (+400) panels are now regression checks. Two new panels (+500 ordinary and +600 degraded) test the frozen guard on unseen scenarios. The six families include null episodes. The [existing shift](../bbk-trainer/neural/controlled_rank_protocol.py) injects noise, weakens quality and attribution cues and can delay buffered activity. Case IDs and content fingerprints must be disjoint across all training, calibration and evaluation populations before training begins.

The primary score is the repository's utility per episode. Each hit earns 1, each false probe costs 0.14 and each wait costs 0.18. Stopping without a probe on a null episode earns 0.45. Precision measures verified hits per probe, recall measures hits per target and F1 uses pooled counts. Exact session accuracy requires every target found and zero false probes, allowing waits. The shifted panel can include unreachable targets. Work counts probes and waits. A false stop leaves at least one feasible target unobserved. Decision CPU time includes observation assembly and action selection, excluding simulator execution, receipt logging and metric calculations.

Activation counts continuation-head calls divided by actual decisions. The graph and GRU still run on every neural decision. A PyTorch hook test counts real calls with the gate closed, open and fitted. The report includes CPU time spent routing during decision making. Neither activation nor CPU time measures energy.

Read results as paired comparisons within a panel. A policy that investigates further can improve recall and utility while reducing precision and exact session accuracy. The report includes individual seed differences for utility, work and exact sessions. Three independent fits support descriptive comparisons only. The experiments do not establish transfer to real traffic, user tables or the BBK board engine.

## Original regression benchmark

Each cell shows the calibrated null-aware control → supervised graph and GRU → layered planner. Each column pools 864 episodes per arm per panel.

| Panel | Utility | Probe F1 | Target recall | Exact sessions | P95 decision CPU, ms |
| --- | --- | --- | --- | --- | --- |
| Kingdoms fresh | 1.663 → 1.751 → 1.719 | 62.5% → 67.0% → 62.6% | 87.5% → 89.5% → 91.7% | 6.8% → 12.5% → 5.4% | 0.91 → 1.10 → 1.41 |
| Kingdoms shifted | 1.580 → 1.674 → 1.651 | 61.9% → 64.5% → 60.1% | 80.8% → 85.4% → 88.4% | 8.9% → 9.1% → 4.3% | 0.78 → 1.11 → 1.56 |
| Infil fresh | 1.904 → 1.843 → 1.911 | 64.1% → 67.8% → 64.4% | 89.5% → 80.7% → 89.5% | 4.2% → 13.0% → 4.6% | 0.59 → 1.13 → 1.22 |
| Infil shifted | 1.641 → 1.574 → 1.684 | 61.0% → 62.7% → 59.7% | 83.2% → 71.3% → 83.5% | 2.9% → 9.8% → 2.2% | 0.36 → 0.90 → 1.13 |

Kingdoms favored the supervised policy for utility, precision and F1. The planner found more targets but used more actions. On Infil the planner learned to pay for waits and reduced premature stopping relative to the supervised policy. Its small fresh utility gain against the calibrated control appeared in only one of three runs. Keep that control as a reference until a larger paired experiment shows whether the gain warrants the CPU cost.

## Original utility gate on the +400 panel

The second run reproduced every ordered receipt hash for the original five arms across the four regression panels. The table below isolates the new +400 panel. Each row pools 864 episodes across three fits. CPU times are local measurements in milliseconds.

| Domain and arm | Planner use | Utility | Precision | Recall | F1 | Exact sessions | P95 per decision | Mean per episode |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Kingdoms calibrated | 0% | 1.728 | 49.28% | 88.30% | 63.25% | 6.83% | 0.663 | 1.885 |
| Kingdoms graph + GRU | 0% | 1.821 | 55.25% | 89.88% | 68.44% | 13.54% | 1.056 | 3.010 |
| Kingdoms full | 100% | 1.761 | 48.33% | 91.00% | 63.13% | 5.56% | 1.379 | 4.453 |
| Kingdoms selective | 25.83% | 1.822 | 55.18% | 89.98% | 68.41% | 13.31% | 1.229 | 3.380 |
| Infil calibrated | 0% | 1.852 | 49.10% | 88.07% | 63.05% | 3.24% | 0.563 | 1.534 |
| Infil graph + GRU | 0% | 1.809 | 59.06% | 79.19% | 67.66% | 12.15% | 1.172 | 3.093 |
| Infil full | 100% | 1.870 | 50.09% | 88.21% | 63.90% | 4.28% | 1.419 | 4.404 |
| Infil selective | 33.14% | 1.853 | 56.72% | 82.61% | 67.26% | 10.07% | 1.376 | 3.455 |

Kingdoms gained only 0.0013 utility over the supervised policy. The supervised policy remains faster and simpler. Infil's selective policy improved F1 over full planning, but its recall fell 5.60 percentage points. The mean utility gain over the supervised model was concentrated in one fit. Under the older shift panel, Infil's selective policy trailed full planning by 0.070 utility and 8.51 recall points. Keep full planning as a comparator when waiting for late evidence matters.

The gate activated on 24.32% of Kingdoms decisions and 34.04% of Infil decisions in the original fresh panel. On shifted cases these rates were 20.05% and 34.18%. The current report preserves this version under `utility_gate`. The `paired_selective` section now compares the guarded policy to each baseline, including the original gate.

## Infil stop safeguard

The router learns the utility of calling the planner. When it skips planning, the immediate score for WAIT is negative and STOP is always nonnegative. A weak window can therefore close the stream before the next window arrives. Preserving temporal state alone cannot recover those missed observations.

On the 288 training-calibration episodes, the original gate stopped early with attainable evidence remaining in 14.58% of episodes. Replacing a premature STOP with WAIT when later observation was possible raised recall from 89.30% to 94.79%, just below full planning at 94.93%. We explored probe floors of 0.04, 0.06 and the immediate break-even point (about 0.123), and considered waiting even on some weak proposed probes. We chose to override STOP alone and use 0.06 to recover recall with better calibration F1 than the more permissive 0.04. This yielded 95.63% recall, 73.37% F1 and 1.39% false stops. These exploratory figures reuse router calibration samples. The held-out evaluation uses disjoint scenarios and unchanged utility, horizon and simulator rules.

WAIT is legal exactly when the public pending fraction is positive in Infil. With four to six turns per episode the fraction remaining on the last turn is at most 0.25 and the smallest two-turn fraction is 1/3. Only public, currently legal probes contribute to the strongest score, with zero when none are visible. The guard masks unavailable probe IDs again before selecting one. In the last slot it can probe or stop but cannot insert a wait.
