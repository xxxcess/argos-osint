# Kingdoms and Infil policy comparison

These are synthetic BBK research environments. Kingdoms exposes checks on a static table. Infil releases buffered, defensive activity summaries across a few turns. Both limit each episode to four, five or six actions. The simulator owns the hidden truth, candidate eligibility, budget and check receipts. This experiment uses no real user records or production checkpoints.

## Reproduction

From the repository root, with Python 3.12, NumPy 2.3.5 and CPU PyTorch 2.16.0 installed, run

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
python3 tools/layered/labs_test.py -v
python3 tools/layered/labs.py --output .agent-scratch/labs/summary.json
```

The report records the runtime versions, fit and population fingerprints, sample decision receipts, ordered receipt hashes, per-seed metrics and paired differences. Timings depend on the host. No trained weights are activated or exported.

## Policy and controls

- `domain_cues` and `adaptive` run the existing [simulator controls](../bbk-trainer/neural/labs_scenarios.py), including each control's own stopping and waiting rule.
- `plain_null_aware` uses the repository's [calibrated probability model](../bbk-trainer/neural/lab_calibration.py) and [null-aware gate](../bbk-trainer/neural/lab_decisions.py). This provides a learned comparator alongside the simpler rules.
- `graph_gru` scores each visible check using a learned 16-channel encoder, a mean message from visible peers sharing the same group, the visible global context and a GRU over previously selected cues and receipts. The first decision starts from zero state. The training objective is binary cross-entropy over visible check outcomes and whether the episode has no targets. The latter controls the expected no-probe bonus. This arm greedily maximizes expected immediate utility, so a costly WAIT cannot beat STOP.
- `layered` uses the identical frozen encoder and adds a learned continuation value. Five iterations of offline fitted Q learning estimate expected future utility after a legal action. The regression target on a logged transition is the largest legal next-action value from the preceding iteration, with zero continuation at STOP and on the last action. Immediate rewards use the frozen supervised estimates and the simulator's utility weights. The training trajectories mix cue-guided actions with random probes and waits. Unobserved alternatives can suffer from extrapolation error.

Both neural policies mask unavailable checks. The simulator validates actions and returns a receipt for the selected check alone. A prediction never counts as a confirmed hit. The decision traces use `-1` for STOP, `10` for WAIT and `0–9` for probe IDs. A false flag on STOP or WAIT denotes the absence of a hit.

## Protocol and metrics

Each of three fits (80121–80123) trains per domain on 64 cases per family. The calibrated control additionally uses 16 calibration cases per family at seed +100. Each policy receives the same 48 fresh cases per family at seed +200 and 48 degraded cases per family at seed +300. The six families include null episodes. The [existing shift](../bbk-trainer/neural/controlled_rank_protocol.py) injects noise, weakens quality and attribution cues and can delay buffered activity. Case IDs and content fingerprints must be disjoint across all training, calibration and evaluation populations before training begins.

The primary score is the repository's utility per episode. Each hit earns 1, each false probe costs 0.14 and each wait costs 0.18. Stopping without a probe on a null episode earns 0.45. Precision measures verified hits per probe, recall measures hits per target and F1 uses pooled counts. Exact session accuracy requires every target found and zero false probes, allowing waits. The shifted panel can include unreachable targets. Work counts probes and waits. A false stop leaves at least one feasible target unobserved. Decision CPU time includes observation assembly and action selection, excluding simulator execution, receipt logging and metric calculations.

Read results as paired comparisons within a panel. A policy that investigates further can improve recall and utility while reducing precision and exact session accuracy. The report includes individual seed differences for utility, work and exact sessions. Three independent fits support descriptive comparisons only. The experiments do not establish transfer to real traffic, user tables or the BBK board engine.

## Local results

Each cell shows the calibrated null-aware control → supervised graph and GRU → layered planner. Each column pools 864 episodes per arm per panel.

| Panel | Utility | Probe F1 | Target recall | Exact sessions | P95 decision CPU, ms |
| --- | --- | --- | --- | --- | --- |
| Kingdoms fresh | 1.663 → 1.751 → 1.719 | 62.5% → 67.0% → 62.6% | 87.5% → 89.5% → 91.7% | 6.8% → 12.5% → 5.4% | 0.91 → 1.10 → 1.41 |
| Kingdoms shifted | 1.580 → 1.674 → 1.651 | 61.9% → 64.5% → 60.1% | 80.8% → 85.4% → 88.4% | 8.9% → 9.1% → 4.3% | 0.78 → 1.11 → 1.56 |
| Infil fresh | 1.904 → 1.843 → 1.911 | 64.1% → 67.8% → 64.4% | 89.5% → 80.7% → 89.5% | 4.2% → 13.0% → 4.6% | 0.59 → 1.13 → 1.22 |
| Infil shifted | 1.641 → 1.574 → 1.684 | 61.0% → 62.7% → 59.7% | 83.2% → 71.3% → 83.5% | 2.9% → 9.8% → 2.2% | 0.36 → 0.90 → 1.13 |

Kingdoms favored the supervised policy for utility, precision and F1. The planner found more targets but used more actions. On Infil the planner learned to pay for waits and reduced premature stopping relative to the supervised policy. Its small fresh utility gain against the calibrated control appeared in only one of three runs. Keep that control as a reference until a larger paired experiment shows whether the gain warrants the CPU cost.
