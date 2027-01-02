# Fleetworks NDP / LNDP Growing Neural Cloud Lab

Research-only, pure Python 3.12 stdlib offline prototype evaluating **when dynamic neural growth helps** and **when fixed-size baselines match or beat it** under Fleetworks-aligned graph bounds. No production crate, collector, checkpoint, UI, or real telemetry is involved.

## Literature Basis

1. **Najarro, Sudhakaran & Risi (2023)**, *Towards Self-Assembling Artificial Neural Networks through Neural Developmental Programs*, [arXiv:2307.08197](https://arxiv.org/abs/2307.08197). Introduces shared local `DiffModel` (message passing), `GenModel` (node replication rule), and `EdgeModel` (edge-weight MLP). Static topology after development (not lifetime activity-adaptive); developmental over-growth can degrade reward.
2. **Nisioti, Plantec, Montero, Pedersen & Risi (2024)**, *Growing Artificial Neural Networks with Neuronal Diversity*, [arXiv:2405.08510](https://arxiv.org/abs/2405.08510). Stabilizes NDP growth via **(a) inherited intrinsic hidden state (lineages)** and **(b) lateral inhibition cooldowns** preventing neighboring nodes from mutating simultaneously, preserving neuronal diversity (mean k-NN distance across hidden-node response profiles).
3. **Plantec, Pedersen, Montero, Nisioti & Risi (ALife 2024)**, *Lifelong Neural Developmental Programs*, [arXiv:2406.09787](https://arxiv.org/abs/2406.09787). Extends NDPs with activity- and feedback-gated structural plasticity (synaptogenesis + pruning) and a spontaneous-activity prior, targeting non-stationary environments.

## Alignment with `graph_policy.rs`

Terminology and edge types mirror [crates/argos-osint-core/src/graph_policy.rs](../../crates/argos-osint-core/src/graph_policy.rs):

| Contract element | `graph_policy.rs` | `tools/ndp-lab` micro-lab |
| --- | --- | --- |
| Node / edge budget | `MAX_NODES = 256`, `MAX_EDGES = 1_024` | `LAB_MAX_NODES = 24`, `LAB_MAX_EDGES = 96` (referenced against `256 / 1024`) |
| Relations (`6`) | `Adjacent`, `Contains`, `Recorded`, `Candidate`, `LastSeen`, `Supports` | Exact same 6 enum names & relation scaling |
| Seed primitive hubs (`5`) | Domain adapter-supplied | Protected `Perception`, `Memory`, `Association`, `Prediction`, `Attention` (plus 6 input + 1 readout = `12` protected seed nodes) |
| Message passing | `Encoder::layers` (`2` layers, `WIDTH = 64`, ReLU, `1/deg` mean) -> `ActionHead` | `MESSAGE_HOPS = 2` synchronous hops, scalar `tanh` neurons, variance-preserving `1/sqrt(deg)` normalization -> linear readout head |

Scalar `1/sqrt(deg)` normalization replaces `1/deg` mean pooling because scalar-neuron chains suffer `1/(deg_out * deg_hub)` (~1/30) vanishing signals/gradients at fan-in 5–15, whereas `graph_policy.rs` uses width-64 embeddings.

## Architectures & Ablations

All 5 core architectures use the exact same antithetic Evolution Strategies (ES) trainer (`train_es` in `models.py`) with elite preservation and deterministic seeds:

- **`FixedSmall`** (`12` nodes, `31` edges, `44` params): `6 inputs -> 5 primitive hubs -> readout`. Low-compute static baseline.
- **`FixedLarge`** (`24` nodes, `79` edges, `104` params): equal-max-capacity static baseline where every pair of input features feeds a dedicated interneuron so growth is not unfairly advantaged by capacity alone.
- **`NDPPlain`** (`85` genome params): Najarro 2023-style `DiffModel` + `GenModel` + `EdgeModel` run for `dev_steps = 5` pre-task. Static during evaluation; **no** lineage intrinsic state, **no** lateral inhibition.
- **`NDPDiversity`** (`103` genome params): Nisioti 2024-style developmental NDP adding persistent `2`-dim inherited intrinsic lineage coordinates and `cooldown_period = 2` lateral inhibition on parent + direct neighbors. Static during evaluation.
- **`LNDPAdaptive`** (`43` genome params): Fleetworks-adapted lifelong cloud starting from the exact `12`-node protected seed graph. During streaming execution it applies:
  - deterministic sinusoidal spontaneous-activity prior (`spont_amp`),
  - feedback-gated local 2-hop delta weight updates scaled by plasticity decay `exp(-lambda * age)` (readout keeps a mild `max(0.45, exp(-0.15 * lambda * age))` floor so newly grown interneurons wire in across drifts),
  - residual-error & activity-gated **neurogenesis** (lateral inhibition + strict `LAB_MAX_NODES`),
  - Hebbian-error **synaptogenesis** (`edge_set` lookup, strict `LAB_MAX_EDGES`),
  - inactivity/low-utility **pruning** (never pruning protected nodes `0..11`),
  - exact deterministic **`reset()`** restoring the canonical seed graph snapshot (SHA-256 verified).

Three explicitly separated **ablations** isolate whether dynamic *growth* or *online plasticity* drives changes:
- **`FixedLarge_plastic`**: `FixedLarge` (`24` nodes, `79` edges) with the identical online local update rule and zero growth.
- **`LNDP_no_growth`**: `LNDPAdaptive` restricted to the `12`-node seed graph (`allow_growth=False`, `allow_pruning=False`).
- **`LNDP_no_decay`**: `LNDPAdaptive` with `use_decay=False` (`lambda = 0.0`).

## Reproducibility

```sh
python3 -m unittest discover -s tools/ndp-lab -p "test_*.py" -v
python3 tools/ndp-lab/run_experiments.py
```

Unit tests (`12/12` passing in `1.316s`): stdlib-only import guard, `graph_policy.rs` constant alignment, node/edge budget enforcement across all 5 architectures, protected-node non-pruning under extreme pruning pressure, exact `reset()` snapshot + SHA-256 + replay determinism, neurogenesis/synaptogenesis/reset cycle, `NDPDiversity` lineage separation & lateral inhibition cooldown firing, monotonic `exp(-lambda * age)` plasticity decay, exact neuronal-diversity metric cases, genome-vs-phenotype accounting, task determinism, and end-to-end runner smoke test.

## Results (Verbatim Default 5-Seed Run)

Command: `python3 tools/ndp-lab/run_experiments.py` (Python 3.12.16, single-threaded CPU, `32.30s` total; `vigil_shift` trains strictly on pre-drift Regime A only and evaluates prequentially on held-out `A -> B -> C` streams of `240` steps; `csv_complexity` trains on mixed 50/50 easy/complex episodes and evaluates static models frozen vs `LNDPAdaptive`/`FixedLarge_plastic`/`LNDP_no_growth` starting from `reset()` per 50-row episode).

```text
Seeds: [0, 1, 2, 3, 4] | LAB_MAX_NODES=24 | LAB_MAX_EDGES=96 | Runtime: 32.30s

### 1. Vigil Regime Shift (`vigil_shift`, A -> B -> C)

| Arch | Pre-drift (A) | Post-drift (B/C) | B Tail / C Tail | Overall | Recov B | Recov C | Mean/Peak N | Pruned N/E | Ops/Step |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `FixedSmall` | 0.710 ± 0.095 | 0.490 ± 0.060 | 0.533 / 0.513 | 0.563 ± 0.037 | 43.0 (4/5) | 56.3 (3/5) | 12.0 / 12.0 | 0.0 / 0.0 | 62.0 |
| `FixedLarge` | 0.685 ± 0.114 | 0.455 ± 0.054 | 0.513 / 0.387 | 0.532 ± 0.035 | 44.8 (4/5) | — (0/5) | 24.0 / 24.0 | 0.0 / 0.0 | 158.0 |
| `NDPPlain` | 0.715 ± 0.050 | 0.427 ± 0.019 | 0.540 / 0.360 | 0.523 ± 0.011 | 47.5 (4/5) | — (0/5) | 19.2 / 19.2 | 0.0 / 0.0 | 119.6 |
| `NDPDiversity` | 0.723 ± 0.053 | 0.479 ± 0.041 | 0.560 / 0.447 | 0.560 ± 0.029 | 47.0 (4/5) | 30.0 (2/5) | 15.8 / 15.8 | 0.0 / 0.0 | 92.4 |
| `LNDPAdaptive` | 0.693 ± 0.051 | 0.524 ± 0.043 | 0.547 / 0.527 | 0.580 ± 0.035 | 39.2 (5/5) | 32.0 (5/5) | 19.9 / 24.0 | 2.8 / 19.6 | 148.5 |
| `FixedLarge_plastic` | 0.792 ± 0.093 | 0.522 ± 0.025 | 0.500 / 0.660 | 0.613 ± 0.042 | 23.5 (2/5) | 44.0 (5/5) | 24.0 / 24.0 | 0.0 / 0.0 | 158.0 |
| `LNDP_no_growth` | 0.733 ± 0.045 | 0.526 ± 0.039 | 0.587 / 0.513 | 0.595 ± 0.040 | 46.5 (4/5) | 19.0 (2/5) | 12.0 / 12.0 | 0.0 / 0.0 | 62.0 |
| `LNDP_no_decay` | 0.680 ± 0.072 | 0.520 ± 0.052 | 0.553 / 0.493 | 0.573 ± 0.057 | 51.2 (4/5) | 38.2 (4/5) | 20.3 / 24.0 | 5.2 / 33.4 | 153.6 |

### 2. Variable-Complexity CSV Discovery (`csv_complexity`)

| Arch | Easy Acc | Complex Acc | Overall Acc | Easy Nodes | Complex Nodes | Peak Nodes | Easy Ops | Complex Ops |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `FixedSmall` | 0.748 ± 0.131 | 0.496 ± 0.038 | 0.622 ± 0.060 | 12.00 | 12.00 | 12.0 | 62.0 | 62.0 |
| `FixedLarge` | 0.705 ± 0.175 | 0.499 ± 0.032 | 0.602 ± 0.088 | 24.00 | 24.00 | 24.0 | 158.0 | 158.0 |
| `NDPPlain` | 0.685 ± 0.124 | 0.526 ± 0.026 | 0.605 ± 0.060 | 19.20 | 19.20 | 19.2 | 119.6 | 119.6 |
| `NDPDiversity` | 0.759 ± 0.065 | 0.511 ± 0.034 | 0.635 ± 0.032 | 14.40 | 14.40 | 14.4 | 81.2 | 81.2 |
| `LNDPAdaptive` | 0.714 ± 0.043 | 0.491 ± 0.010 | 0.602 ± 0.026 | 16.84 | 19.00 | 24.0 | 98.8 | 126.2 |
| `FixedLarge_plastic` | 0.749 ± 0.116 | 0.476 ± 0.013 | 0.612 ± 0.061 | 24.00 | 24.00 | 24.0 | 158.0 | 158.0 |
| `LNDP_no_growth` | 0.701 ± 0.054 | 0.493 ± 0.040 | 0.597 ± 0.035 | 12.00 | 12.00 | 12.0 | 62.0 | 62.0 |

### 3. Structural Diagnostics (`diagnostics`)

| Arch | Hidden Nodes | k-NN Cosine Dist | k-NN Euclid Dist | Genome Params | Phenotype Params | Ratio (Phen/Gen) | Reset Exact? |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `FixedSmall` | 5.0 | 0.861 ± 0.139 | 4.277 ± 0.746 | 44 | 44.0 | 1.00x | YES (mutated=True) |
| `FixedLarge` | 17.0 | 0.345 ± 0.076 | 2.103 ± 0.564 | 104 | 104.0 | 1.00x | YES (mutated=True) |
| `NDPPlain` | 12.2 | 0.210 ± 0.380 | 1.160 ± 1.461 | 85 | 80.0 | 0.94x | YES (mutated=True) |
| `NDPDiversity` | 8.8 | 0.554 ± 0.396 | 2.967 ± 1.734 | 103 | 63.0 | 0.61x | YES (mutated=True) |
| `LNDPAdaptive` | 16.0 | 0.150 ± 0.037 | 1.090 ± 0.491 | 43 | 118.8 | 2.76x | YES (mutated=True) |
```

*(Note on `diagnostics` timing: diversity and parameter counts are measured on each model's post-`vigil_shift` graph immediately before `verify_reset_determinism()` resets and replays `models[0]`.)*

<details>
<summary>Verbatim JSON Summary (5 seeds)</summary>

```json
{
  "meta": {
    "seeds": [
      0,
      1,
      2,
      3,
      4
    ],
    "generations": 10,
    "half_pop": 4,
    "regime_len": 80,
    "lab_max_nodes": 24,
    "lab_max_edges": 96,
    "runtime_sec": 32.299
  },
  "vigil_shift": {
    "core": [
      {
        "arch": "FixedSmall",
        "n_seeds": 5,
        "pre_acc_mean": 0.71,
        "pre_acc_std": 0.095,
        "post_b_acc_mean": 0.525,
        "post_b_acc_std": 0.065,
        "post_b_tail_acc_mean": 0.5333,
        "post_b_tail_acc_std": 0.1054,
        "post_c_acc_mean": 0.455,
        "post_c_acc_std": 0.0694,
        "post_c_tail_acc_mean": 0.5133,
        "post_c_tail_acc_std": 0.1538,
        "post_acc_mean": 0.49,
        "post_acc_std": 0.0596,
        "overall_acc_mean": 0.5633,
        "overall_acc_std": 0.0367,
        "mean_nodes_mean": 12.0,
        "mean_nodes_std": 0.0,
        "peak_nodes_mean": 12.0,
        "peak_nodes_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0,
        "pruned_edges_mean": 0.0,
        "pruned_edges_std": 0.0,
        "ops_per_step_mean": 62.0,
        "ops_per_step_std": 0.0,
        "recovery_b_mean": 43.0,
        "recovery_b_hits": "4/5",
        "recovery_c_mean": 56.33,
        "recovery_c_hits": "3/5"
      },
      {
        "arch": "FixedLarge",
        "n_seeds": 5,
        "pre_acc_mean": 0.685,
        "pre_acc_std": 0.1137,
        "post_b_acc_mean": 0.5125,
        "post_b_acc_std": 0.0637,
        "post_b_tail_acc_mean": 0.5133,
        "post_b_tail_acc_std": 0.1043,
        "post_c_acc_mean": 0.3975,
        "post_c_acc_std": 0.0463,
        "post_c_tail_acc_mean": 0.3867,
        "post_c_tail_acc_std": 0.1017,
        "post_acc_mean": 0.455,
        "post_acc_std": 0.0538,
        "overall_acc_mean": 0.5317,
        "overall_acc_std": 0.0349,
        "mean_nodes_mean": 24.0,
        "mean_nodes_std": 0.0,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0,
        "pruned_edges_mean": 0.0,
        "pruned_edges_std": 0.0,
        "ops_per_step_mean": 158.0,
        "ops_per_step_std": 0.0,
        "recovery_b_mean": 44.75,
        "recovery_b_hits": "4/5",
        "recovery_c_mean": null,
        "recovery_c_hits": "0/5"
      },
      {
        "arch": "NDPPlain",
        "n_seeds": 5,
        "pre_acc_mean": 0.715,
        "pre_acc_std": 0.0503,
        "post_b_acc_mean": 0.5,
        "post_b_acc_std": 0.0523,
        "post_b_tail_acc_mean": 0.54,
        "post_b_tail_acc_std": 0.0548,
        "post_c_acc_mean": 0.355,
        "post_c_acc_std": 0.036,
        "post_c_tail_acc_mean": 0.36,
        "post_c_tail_acc_std": 0.0548,
        "post_acc_mean": 0.4275,
        "post_acc_std": 0.0191,
        "overall_acc_mean": 0.5233,
        "overall_acc_std": 0.0105,
        "mean_nodes_mean": 19.2,
        "mean_nodes_std": 6.5727,
        "peak_nodes_mean": 19.2,
        "peak_nodes_std": 6.5727,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0,
        "pruned_edges_mean": 0.0,
        "pruned_edges_std": 0.0,
        "ops_per_step_mean": 119.6,
        "ops_per_step_std": 52.5814,
        "recovery_b_mean": 47.5,
        "recovery_b_hits": "4/5",
        "recovery_c_mean": null,
        "recovery_c_hits": "0/5"
      },
      {
        "arch": "NDPDiversity",
        "n_seeds": 5,
        "pre_acc_mean": 0.7225,
        "pre_acc_std": 0.0526,
        "post_b_acc_mean": 0.535,
        "post_b_acc_std": 0.0445,
        "post_b_tail_acc_mean": 0.56,
        "post_b_tail_acc_std": 0.0796,
        "post_c_acc_mean": 0.4225,
        "post_c_acc_std": 0.0511,
        "post_c_tail_acc_mean": 0.4467,
        "post_c_tail_acc_std": 0.065,
        "post_acc_mean": 0.4787,
        "post_acc_std": 0.0411,
        "overall_acc_mean": 0.56,
        "overall_acc_std": 0.029,
        "mean_nodes_mean": 15.8,
        "mean_nodes_std": 5.4955,
        "peak_nodes_mean": 15.8,
        "peak_nodes_std": 5.4955,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0,
        "pruned_edges_mean": 0.0,
        "pruned_edges_std": 0.0,
        "ops_per_step_mean": 92.4,
        "ops_per_step_std": 43.9636,
        "recovery_b_mean": 47.0,
        "recovery_b_hits": "4/5",
        "recovery_c_mean": 30.0,
        "recovery_c_hits": "2/5"
      },
      {
        "arch": "LNDPAdaptive",
        "n_seeds": 5,
        "pre_acc_mean": 0.6925,
        "pre_acc_std": 0.0505,
        "post_b_acc_mean": 0.5325,
        "post_b_acc_std": 0.0563,
        "post_b_tail_acc_mean": 0.5467,
        "post_b_tail_acc_std": 0.0558,
        "post_c_acc_mean": 0.515,
        "post_c_acc_std": 0.1058,
        "post_c_tail_acc_mean": 0.5267,
        "post_c_tail_acc_std": 0.1657,
        "post_acc_mean": 0.5237,
        "post_acc_std": 0.0432,
        "overall_acc_mean": 0.58,
        "overall_acc_std": 0.0345,
        "mean_nodes_mean": 19.8558,
        "mean_nodes_std": 2.5957,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "pruned_nodes_mean": 2.8,
        "pruned_nodes_std": 2.7749,
        "pruned_edges_mean": 19.6,
        "pruned_edges_std": 16.288,
        "ops_per_step_mean": 148.5183,
        "ops_per_step_std": 22.5727,
        "recovery_b_mean": 39.2,
        "recovery_b_hits": "5/5",
        "recovery_c_mean": 32.0,
        "recovery_c_hits": "5/5"
      }
    ],
    "ablations": [
      {
        "arch": "FixedLarge_plastic",
        "n_seeds": 5,
        "pre_acc_mean": 0.7925,
        "pre_acc_std": 0.093,
        "post_b_acc_mean": 0.485,
        "post_b_acc_std": 0.0757,
        "post_b_tail_acc_mean": 0.5,
        "post_b_tail_acc_std": 0.0707,
        "post_c_acc_mean": 0.56,
        "post_c_acc_std": 0.1095,
        "post_c_tail_acc_mean": 0.66,
        "post_c_tail_acc_std": 0.1754,
        "post_acc_mean": 0.5225,
        "post_acc_std": 0.0252,
        "overall_acc_mean": 0.6125,
        "overall_acc_std": 0.0424,
        "mean_nodes_mean": 24.0,
        "mean_nodes_std": 0.0,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0,
        "pruned_edges_mean": 0.0,
        "pruned_edges_std": 0.0,
        "ops_per_step_mean": 158.0,
        "ops_per_step_std": 0.0,
        "recovery_b_mean": 23.5,
        "recovery_b_hits": "2/5",
        "recovery_c_mean": 44.0,
        "recovery_c_hits": "5/5"
      },
      {
        "arch": "LNDP_no_growth",
        "n_seeds": 5,
        "pre_acc_mean": 0.7325,
        "pre_acc_std": 0.0447,
        "post_b_acc_mean": 0.5425,
        "post_b_acc_std": 0.0505,
        "post_b_tail_acc_mean": 0.5867,
        "post_b_tail_acc_std": 0.0298,
        "post_c_acc_mean": 0.51,
        "post_c_acc_std": 0.1116,
        "post_c_tail_acc_mean": 0.5133,
        "post_c_tail_acc_std": 0.1304,
        "post_acc_mean": 0.5262,
        "post_acc_std": 0.0394,
        "overall_acc_mean": 0.595,
        "overall_acc_std": 0.0402,
        "mean_nodes_mean": 12.0,
        "mean_nodes_std": 0.0,
        "peak_nodes_mean": 12.0,
        "peak_nodes_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0,
        "pruned_edges_mean": 0.0,
        "pruned_edges_std": 0.0,
        "ops_per_step_mean": 62.0,
        "ops_per_step_std": 0.0,
        "recovery_b_mean": 46.5,
        "recovery_b_hits": "4/5",
        "recovery_c_mean": 19.0,
        "recovery_c_hits": "2/5"
      },
      {
        "arch": "LNDP_no_decay",
        "n_seeds": 5,
        "pre_acc_mean": 0.68,
        "pre_acc_std": 0.0716,
        "post_b_acc_mean": 0.54,
        "post_b_acc_std": 0.0596,
        "post_b_tail_acc_mean": 0.5533,
        "post_b_tail_acc_std": 0.0691,
        "post_c_acc_mean": 0.5,
        "post_c_acc_std": 0.1244,
        "post_c_tail_acc_mean": 0.4933,
        "post_c_tail_acc_std": 0.1978,
        "post_acc_mean": 0.52,
        "post_acc_std": 0.0518,
        "overall_acc_mean": 0.5733,
        "overall_acc_std": 0.0568,
        "mean_nodes_mean": 20.3483,
        "mean_nodes_std": 2.2267,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "pruned_nodes_mean": 5.2,
        "pruned_nodes_std": 1.9235,
        "pruned_edges_mean": 33.4,
        "pruned_edges_std": 12.4619,
        "ops_per_step_mean": 153.5633,
        "ops_per_step_std": 13.5666,
        "recovery_b_mean": 51.25,
        "recovery_b_hits": "4/5",
        "recovery_c_mean": 38.25,
        "recovery_c_hits": "4/5"
      }
    ]
  },
  "csv_complexity": {
    "core": [
      {
        "arch": "FixedSmall",
        "n_seeds": 5,
        "easy_acc_mean": 0.748,
        "easy_acc_std": 0.1307,
        "complex_acc_mean": 0.496,
        "complex_acc_std": 0.0384,
        "overall_acc_mean": 0.622,
        "overall_acc_std": 0.0604,
        "easy_nodes_mean": 12.0,
        "easy_nodes_std": 0.0,
        "complex_nodes_mean": 12.0,
        "complex_nodes_std": 0.0,
        "peak_nodes_mean": 12.0,
        "peak_nodes_std": 0.0,
        "easy_ops_mean": 62.0,
        "easy_ops_std": 0.0,
        "complex_ops_mean": 62.0,
        "complex_ops_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0
      },
      {
        "arch": "FixedLarge",
        "n_seeds": 5,
        "easy_acc_mean": 0.7053,
        "easy_acc_std": 0.1746,
        "complex_acc_mean": 0.4993,
        "complex_acc_std": 0.0324,
        "overall_acc_mean": 0.6023,
        "overall_acc_std": 0.0885,
        "easy_nodes_mean": 24.0,
        "easy_nodes_std": 0.0,
        "complex_nodes_mean": 24.0,
        "complex_nodes_std": 0.0,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "easy_ops_mean": 158.0,
        "easy_ops_std": 0.0,
        "complex_ops_mean": 158.0,
        "complex_ops_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0
      },
      {
        "arch": "NDPPlain",
        "n_seeds": 5,
        "easy_acc_mean": 0.6847,
        "easy_acc_std": 0.1241,
        "complex_acc_mean": 0.526,
        "complex_acc_std": 0.0264,
        "overall_acc_mean": 0.6053,
        "overall_acc_std": 0.0599,
        "easy_nodes_mean": 19.2,
        "easy_nodes_std": 6.5727,
        "complex_nodes_mean": 19.2,
        "complex_nodes_std": 6.5727,
        "peak_nodes_mean": 19.2,
        "peak_nodes_std": 6.5727,
        "easy_ops_mean": 119.6,
        "easy_ops_std": 52.5814,
        "complex_ops_mean": 119.6,
        "complex_ops_std": 52.5814,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0
      },
      {
        "arch": "NDPDiversity",
        "n_seeds": 5,
        "easy_acc_mean": 0.7587,
        "easy_acc_std": 0.0649,
        "complex_acc_mean": 0.5107,
        "complex_acc_std": 0.0339,
        "overall_acc_mean": 0.6347,
        "overall_acc_std": 0.0321,
        "easy_nodes_mean": 14.4,
        "easy_nodes_std": 5.3666,
        "complex_nodes_mean": 14.4,
        "complex_nodes_std": 5.3666,
        "peak_nodes_mean": 14.4,
        "peak_nodes_std": 5.3666,
        "easy_ops_mean": 81.2,
        "easy_ops_std": 42.9325,
        "complex_ops_mean": 81.2,
        "complex_ops_std": 42.9325,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0
      },
      {
        "arch": "LNDPAdaptive",
        "n_seeds": 5,
        "easy_acc_mean": 0.714,
        "easy_acc_std": 0.0429,
        "complex_acc_mean": 0.4907,
        "complex_acc_std": 0.0104,
        "overall_acc_mean": 0.6023,
        "overall_acc_std": 0.0256,
        "easy_nodes_mean": 16.836,
        "easy_nodes_std": 3.6052,
        "complex_nodes_mean": 19.0,
        "complex_nodes_std": 2.8878,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "easy_ops_mean": 98.7627,
        "easy_ops_std": 23.9326,
        "complex_ops_mean": 126.2147,
        "complex_ops_std": 17.3139,
        "pruned_nodes_mean": 7.8,
        "pruned_nodes_std": 5.2154
      }
    ],
    "ablations": [
      {
        "arch": "FixedLarge_plastic",
        "n_seeds": 5,
        "easy_acc_mean": 0.7487,
        "easy_acc_std": 0.1164,
        "complex_acc_mean": 0.476,
        "complex_acc_std": 0.0128,
        "overall_acc_mean": 0.6123,
        "overall_acc_std": 0.0607,
        "easy_nodes_mean": 24.0,
        "easy_nodes_std": 0.0,
        "complex_nodes_mean": 24.0,
        "complex_nodes_std": 0.0,
        "peak_nodes_mean": 24.0,
        "peak_nodes_std": 0.0,
        "easy_ops_mean": 158.0,
        "easy_ops_std": 0.0,
        "complex_ops_mean": 158.0,
        "complex_ops_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0
      },
      {
        "arch": "LNDP_no_growth",
        "n_seeds": 5,
        "easy_acc_mean": 0.7013,
        "easy_acc_std": 0.0537,
        "complex_acc_mean": 0.4933,
        "complex_acc_std": 0.0397,
        "overall_acc_mean": 0.5973,
        "overall_acc_std": 0.0352,
        "easy_nodes_mean": 12.0,
        "easy_nodes_std": 0.0,
        "complex_nodes_mean": 12.0,
        "complex_nodes_std": 0.0,
        "peak_nodes_mean": 12.0,
        "peak_nodes_std": 0.0,
        "easy_ops_mean": 62.0,
        "easy_ops_std": 0.0,
        "complex_ops_mean": 62.0,
        "complex_ops_std": 0.0,
        "pruned_nodes_mean": 0.0,
        "pruned_nodes_std": 0.0
      }
    ]
  },
  "diagnostics": {
    "by_arch": [
      {
        "arch": "FixedSmall",
        "hidden_nodes_mean": 5.0,
        "knn_cosine_mean": 0.8612,
        "knn_cosine_std": 0.1394,
        "knn_euclid_mean": 4.2774,
        "knn_euclid_std": 0.7458,
        "genome_params": 44,
        "phenotype_params_mean": 44.0,
        "compression_ratio_mean": 1.0,
        "reset_check": {
          "arch": "FixedSmall",
          "exact_reset": true,
          "exact_replay": true,
          "state_mutated": true,
          "digest_initial": "114b2096e38e75dd",
          "digest_after_1": "759fa8c85fa80f13",
          "digest_reset": "114b2096e38e75dd",
          "nodes_after": 12,
          "edges_after": 31
        }
      },
      {
        "arch": "FixedLarge",
        "hidden_nodes_mean": 17.0,
        "knn_cosine_mean": 0.3447,
        "knn_cosine_std": 0.0764,
        "knn_euclid_mean": 2.1035,
        "knn_euclid_std": 0.5638,
        "genome_params": 104,
        "phenotype_params_mean": 104.0,
        "compression_ratio_mean": 1.0,
        "reset_check": {
          "arch": "FixedLarge",
          "exact_reset": true,
          "exact_replay": true,
          "state_mutated": true,
          "digest_initial": "16466564e164cd1e",
          "digest_after_1": "760a2b7f5178a62a",
          "digest_reset": "16466564e164cd1e",
          "nodes_after": 24,
          "edges_after": 79
        }
      },
      {
        "arch": "NDPPlain",
        "hidden_nodes_mean": 12.2,
        "knn_cosine_mean": 0.2099,
        "knn_cosine_std": 0.38,
        "knn_euclid_mean": 1.16,
        "knn_euclid_std": 1.4611,
        "genome_params": 85,
        "phenotype_params_mean": 80.0,
        "compression_ratio_mean": 0.941,
        "reset_check": {
          "arch": "NDPPlain",
          "exact_reset": true,
          "exact_replay": true,
          "state_mutated": true,
          "digest_initial": "57fa5d567d7f4074",
          "digest_after_1": "f0f80b5be2b80fc3",
          "digest_reset": "57fa5d567d7f4074",
          "nodes_after": 24,
          "edges_after": 79
        }
      },
      {
        "arch": "NDPDiversity",
        "hidden_nodes_mean": 8.8,
        "knn_cosine_mean": 0.5543,
        "knn_cosine_std": 0.3959,
        "knn_euclid_mean": 2.9666,
        "knn_euclid_std": 1.7342,
        "genome_params": 103,
        "phenotype_params_mean": 63.0,
        "compression_ratio_mean": 0.612,
        "reset_check": {
          "arch": "NDPDiversity",
          "exact_reset": true,
          "exact_replay": true,
          "state_mutated": true,
          "digest_initial": "c5a761b76e4b1087",
          "digest_after_1": "468191bc654b0769",
          "digest_reset": "c5a761b76e4b1087",
          "nodes_after": 19,
          "edges_after": 59
        }
      },
      {
        "arch": "LNDPAdaptive",
        "hidden_nodes_mean": 16.0,
        "knn_cosine_mean": 0.1504,
        "knn_cosine_std": 0.0375,
        "knn_euclid_mean": 1.0901,
        "knn_euclid_std": 0.4913,
        "genome_params": 43,
        "phenotype_params_mean": 118.8,
        "compression_ratio_mean": 2.763,
        "reset_check": {
          "arch": "LNDPAdaptive",
          "exact_reset": true,
          "exact_replay": true,
          "state_mutated": true,
          "digest_initial": "974500a9bffcf7f0",
          "digest_after_1": "1f680b04654d65cb",
          "digest_reset": "974500a9bffcf7f0",
          "nodes_after": 24,
          "edges_after": 96
        }
      }
    ]
  }
}
```
</details>

### Sensitivity Note (Higher ES Budget, 3 Seeds)

Running `python3 tools/ndp-lab/run_experiments.py --seeds 0 1 2 --generations 14 --half-pop 5` (`38.88s`, more evals for the 104-param fixed baseline) shifted `csv_complexity` sharply in favor of `FixedLarge` (`easy=0.869 ± 0.027`, `overall=0.685 ± 0.022`, `158.0` ops/step) vs `LNDPAdaptive` (`easy=0.701 ± 0.048`, `overall=0.590 ± 0.023`, `13.17` easy nodes vs `18.28` complex nodes) and `FixedSmall` (`easy=0.619 ± 0.092`, `overall=0.572 ± 0.044`). On `vigil_shift`, `FixedLarge_plastic` (`0.604 ± 0.027`) still slightly beat `LNDPAdaptive` (`0.600 ± 0.019`) and `LNDP_no_decay` (`0.597 ± 0.017`, `9.0 / 58.0` pruned N/E).

## Honest Takeaways

1. **Online local plasticity—not structural growth alone—drove non-stationary drift adaptation.** Among the 5 core arms on `vigil_shift`, `LNDPAdaptive` was strongest post-drift (`0.524 ± 0.043`, recovering `5/5` seeds in both B and C), whereas static `NDPPlain` dropped below `FixedSmall` (`0.427` vs `0.490`, `0/5` in C). However, the ablation controls proved that **`FixedLarge_plastic`** (`0.613 ± 0.042` overall, `0.660` C-tail) and **`LNDP_no_growth`** (`0.595 ± 0.040` overall at **`62.0` vs `148.5` ops/step**) matched or beat `LNDPAdaptive` (`0.580 ± 0.035`). Plasticity decay (`exp(-lambda * age)`) primarily damped node/edge churn (`2.8 / 19.6` pruned vs `5.2 / 33.4` without decay).
2. **Dynamic complexity scaling worked mechanically, without beating static accuracy.** On `csv_complexity`, `LNDPAdaptive` stayed smaller on easy 1-factor CSVs (`16.84` nodes, `98.8` ops/step) than on complex multi-subgroup CSVs (`19.00` nodes, `126.2` ops/step) — and `13.17` vs `18.28` at the higher ES budget — but **lost overall accuracy** to `NDPDiversity` (`0.635`) and `FixedSmall` (`0.622`) in the 5-seed default run, and decisively lost to `FixedLarge` (`0.685`) at the higher ES budget, because cold-start episodes incur online regret.
3. **Nisioti et al. (2024) diversity mechanisms prevented `NDPPlain` collapse, with a node-count confound.** `NDPDiversity` raised mean k-NN cosine distance from `0.210` to `0.554` (Euclidean `1.160 -> 2.967`) and beat `NDPPlain` on both benchmarks while using fewer nodes (`8.8` vs `12.2` hidden post-`vigil_shift`). Lower node count itself raises k-NN distance (compare `FixedSmall`'s `0.861` at 5 hubs), so future checks should compare diversity at matched node counts. Notably, `LNDPAdaptive` had the lowest cosine diversity (`0.150`), suggesting online neurogenesis inherits homogenization unless paired with explicit diversity pressure.
4. **Compact genomes only compress when phenotype scale exceeds the shared rule MLP.** At `LAB_MAX_NODES = 24`, `LNDPAdaptive` compressed `2.76x` (`43 -> 118.8`), `NDPPlain` barely broke even (`85 -> 80.0`, `0.94x`), and `NDPDiversity` expanded (`103 -> 63.0`, `0.61x`).
5. **Known limitations of this micro-lab:**
   - **Coupled XOR parity unsolved:** No architecture exceeded `0.526` on `csv_complexity` `complex_acc` (`f2*f3 + f4*f5 - 0.55*f0*f1`) under `10 gens x 8 evals` ES. Evaluating whether dynamic interneurons actually add *representational capacity* on hard interactions requires gradient-based inner loops or explicit feature-product modules.
   - **Windowed recovery threshold variance:** Even static `FixedSmall` hit the 10-step `0.75` window occasionally (`4/5` B, `3/5` C) via sampling variance on noisy binary labels; sustained tail accuracy (`B Tail / C Tail`) is more diagnostic than first-crossing step alone.
   - **Reset determinism passes:** All 5 core architectures achieved exact snapshot equality, exact SHA-256 digest restoration, and exact replay outputs (`mutated=True`).

## Next-Step Recommendations (Mapped to Fleetworks)

- **`crates/argos-osint-core/src/graph_policy.rs`** — Keep `Encoder` bounded (`MAX_NODES = 256`, `MAX_EDGES = 1_024`, 6 `Relation` types) and static for deterministic inference paths. Do **not** add unbounded neurogenesis into the Rust encoder; if online plasticity is ever trialed, gate it behind an explicit bounded adapter mode with protected seed nodes and exact `reset()` snapshot tests, because `LNDP_no_growth` matched `LNDPAdaptive` at `0.42x` the compute. Consider testing `1/sqrt(deg)` scaling only if deeper or wider scalar channels exhibit hub dilution.
- **PR `#233` (`tools/reasoning/`)** — Based on `refs/remotes/pr/233:tools/reasoning/README.md`, hard-max propagation / hybrid loops showed domain-specific gains while shared edges did not consistently beat flat blends. Before adding dynamic node growth there, run an **ablation matching fixed-size + online/looped state** (analogous to `FixedLarge_plastic` and `LNDP_no_growth` here) so extra message-passing compute is not mistaken for topological benefit.
- **PR `#236` / `#238` (`tools/layered/`)** — *(Branch refs not fetched in this checkout; no metrics inspected.)* Treat the `NDPDiversity` vs `NDPPlain` result as a design checklist: if layered architectures allocate dynamic neurons or layers, track **matched-node-count k-NN hidden-state diversity** and **genome-vs-phenotype parameter ratio** before assuming growth helps.
- **PR `#239` (`tools/vigil-correlation/`)** — Based on `tools/vigil-correlation/README.md` (present in this checkout; PR branch itself not separately fetched), the Vigil pilot enforces structural guards (`<=5%` calibration false-link target, missing-stream `uncertain` resolution) over a fixed `6`-node relational GNN/GRU. Do **not** replace that guarded static scorer with an online-growing cloud: unguarded neurogenesis under drift can add variance without fixing missing attribution or benign lookalikes. Instead, test **plasticity-only / decayed-state adaptation** (`LNDP_no_growth` analogue) strictly on shifted offline cohorts with Wilson false-link intervals and a protected `reset()` contract.
- **PR `#245` (`tools/workstation-discovery/`)** — *(Branch ref not fetched in this checkout; no metrics inspected.)* Our `csv_complexity` result cautions against cold-start growth on short schemas (`<=50` rows): pre-trained fixed baselines (`FixedLarge` at higher budget, `FixedSmall` at low compute) outperformed online growth on easy 1-factor tasks. If adaptive capacity is explored for schema discovery, gate growth behind a complexity/residual signal only *after* a strong frozen baseline fails, and verify it solves multi-subgroup interactions rather than merely expanding node count.
- **PR `#249` (`tools/workstation-data-vision/`)** — *(Branch ref not fetched in this checkout; no metrics inspected.)* Apply the `diagnostics` protocol directly: report `genome_params` vs `phenotype_effective_params`, compute ops per step on easy vs complex inputs, and verify deterministic `reset()` digests before shipping any dynamic graph module in Studio data-vision workflows.
