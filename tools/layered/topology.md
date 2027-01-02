# Can an opening survey choose a better graph?

**Keep the current policies.** Surveying once saved decision time compared with repeated selection. The strongest fixed graphs remained competitive and usually cheaper. The best next target is identifying *when exchanging evidence can change the decision*. In the confirmation run, the three fixed graphs gave different utility scores on only 505 of 3,456 investigations (14.6%). Equal scores can still hide different action sequences.

This study tests three questions. Does changing the connections improve the final product? Can a selector trained on one task transfer to another? Does making the choice once at the start preserve quality while reducing inference cost? The experiments used offline, local CPU evaluation. No model was activated or installed.

## One survey or repeated selection?

For Kingdoms and Infiltration, an opening survey counts visible probes, measures connections among candidates with a shared key, and summarizes eight cues. It chooses **all eligible peers**, **the nearest eligible peer**, or **no peer messages**. The rule stays fixed for the investigation. The actual neighbors can change as evidence arrives. Actions still use memory, pooling, legal masks and the existing planner. The survey gets no hidden outcomes, future arrivals or degradation label.

The original comparison covered 3,456 simulated investigations under six policies. Using those paired outcomes as development data, a ridge regression predicted each graph's episode utility relative to all peers. In each of three folds the selector learned from the other two fit seeds. A second selector used the opposite task's two seeds. The repeated selector instead predicts local loss reduction for each recipient on each step. These policies differ in training objective and granularity as well as selection frequency.

The exploratory opening selector narrowly led the fixed choices on Infiltration (1.7882 vs 1.7867). We then froze the selectors and ran **3,456 new investigations under seven policies** (24,192 rollouts). Each domain has 864 fresh and 864 degraded cases. We checked content separation and verified that every opening and transfer replay exactly matched the corresponding fixed policy's action receipts.

| Policy | Kingdoms utility | F1 | CPU ms | Infiltration utility | F1 | CPU ms |
|---|---:|---:|---:|---:|---:|---:|
| Selective baseline | 1.7195 | 65.92% | 2.60 | 1.8134 | 65.57% | 3.27 |
| All peers | 1.7263 | 66.22% | 3.64 | 1.8309 | 66.10% | 4.89 |
| Nearest peer | 1.7218 | 65.94% | 4.65 | 1.8297 | 66.04% | 5.90 |
| No peer messages | **1.7336** | 65.85% | 3.91 | 1.8306 | 66.02% | 4.75 |
| Repeated selector | 1.7314 | 66.04% | 5.38 | 1.8276 | 65.95% | 6.61 |
| Opening survey | 1.7272 | 66.07% | 4.53 | 1.8299 | 66.05% | 5.33 |
| Opening survey from other task | 1.7325 | 65.89% | 4.17 | **1.8322** | 66.13% | 5.25 |

Utility rewards useful discoveries and charges for mistakes and work under the simulator's common budget. F1 balances precision and recall. CPU is the sum of timed decisions per episode, averaged across episodes, including the opening observation and choice. Time per decision at the 95th percentile fell from 1.82 to 1.59 ms in Kingdoms and 2.06 to 1.73 ms in Infiltration when choosing once. All timings are from a shared Linux host.

**Transfer is plausible but unproven.** Against the best observed fixed choice, opening utility changed by −0.00633 in Kingdoms (95% interval −0.01660 to +0.00343) and −0.00107 in Infiltration (−0.00749 to +0.00583). The Kingdoms selector transferred to Infiltration gained 0.00126 against all peers (−0.00420 to +0.00672). Its gain over the simpler selective baseline was 0.01877 (+0.00321 to +0.03309). That comparison includes the change of readout. The fixed parallel controls isolate the extra value of selection.

The opening selector chose all, nearest and no peers 721, 686 and 321 times in Kingdoms and 335, 617 and 776 times in Infiltration. The graph changed utility in 244 and 261 cases respectively. Intervals resample whole paired scenes 4,000 times within fit and panel. They condition on three fits and omit uncertainty from model selection and multiple comparisons.

| Task and evidence | Highest fixed utility in development | Highest fixed utility in confirmation |
|---|---|---|
| Kingdoms, fresh | All peers 1.7591 | All peers 1.7785 |
| Kingdoms, degraded | Nearest 1.7125 | No peers 1.6896 |
| Infiltration, fresh | All peers 1.8786 | No peers 1.9456 |
| Infiltration, degraded | No peers 1.6961 | All peers 1.7179 |

Only one of four rankings repeated. A rule that disconnects groups whenever data quality drops would have failed on fresh test populations. For Kingdoms the top fixed choice also depends on the objective. No peers gave the largest utility while all peers gave the highest F1.

## Dataset Studio and Fleetworks Vigil

**Tested with the checked-in artifacts.** Studio's sampled v1 Rust replay supplies scored candidates. We checked baseline selection against Rust before changing only how admitted candidates share scores through common fields. Each budget used 800 training and 800 separate generated test tables. A hit requires verification and the expected field roles.

| Studio budget | Baseline hits | Shared fields | Mixed | Learned | Abstained |
|---|---:|---:|---:|---:|---:|
| Primary | 86 | 86 | 86 | 86 | 638 |
| Expanded | 81 | 86 | 81 | 84 | 616 |

Only 41 primary training cases offered alternatives and none distinguished their correctness. For expanded search, 9 of 118 alternatives distinguished the graphs. Shared fields changed 73 expanded choices and gained five hits. The learned reranker changed 12 and gained three. The expanded reranking p95 rose from 0.0021 to 0.0421 ms for learned selection, excluding Rust generation and verification. **All methods abstained on all seven public snapshots.** These tables provide an admission check only. Routing after admission cannot recover candidates that never reach it.

Vigil's bundled v1 used its original threshold and eligibility mask on 3,456 held-out generated challenges after 3,456 training cases. The selector filters observations before prediction. Accepted actions count any choice allowed by the scenario's desired set. A missed action is separately counted by the challenge evaluator.

| Vigil context | Accepted decisions | Misses | Unnecessary | CPU p95 ms |
|---|---:|---:|---:|---:|
| Baseline | 2,856 | 118 | 5 | 0.738 |
| Related observations | 2,866 | 118 | 0 | 0.869 |
| Current focus only | 1,756 | 300 | 200 | 0.887 |
| Learned | 2,879 | 134 | 0 | 1.011 |

**Do not promote the aggregate winner.** Learned selection bought 23 more accepted decisions at the cost of 16 extra misses. The related-observation filter deserves a separate safety evaluation. The CPU window covers selection through prediction after encoding. These synthetic cases cannot establish real incident detection performance.

## What changed with the same neural weights?

Each pilot used five fits and the same 3,072 shifted test sessions per task across fits and arms. Nightly's hybrid is a separate reference. All newer arms within a fit shared a verified backbone fingerprint. Studio scores verified finding F1. Vigil scores post-onset alert recall, even if the type was wrong. False alerts are measured on benign sessions. CPU is the mean of per-fit p95 thread time for a single decision including legal selection.

| Policy | Studio F1 | CPU ms | Vigil recall | False alerts | CPU ms |
|---|---:|---:|---:|---:|---:|
| Nightly hybrid refit | 68.77% | 0.046 | 14.75% | 5.62% | 0.031 |
| Selective reference | 77.46% | 0.439 | 49.27% | 4.91% | 0.283 |
| Parallel readout | 76.76% | 0.933 | 49.84% | 4.89% | 0.486 |
| Early exit alone | 75.76% | 0.297 | 50.55% | 4.84% | 0.235 |
| Full graph | 77.46% | 0.547 | 48.69% | 4.77% | 0.581 |
| Single emitter | 77.46% | 0.678 | 50.70% | 4.97% | 0.691 |
| Three-way selector | 77.46% | 0.766 | 49.23% | 4.81% | 1.335 |
| Six-way selector | 77.46% | 0.763 | 49.45% | 4.82% | 0.684 |
| Six-way transfer | 77.46% | 0.821 | 49.97% | 4.95% | 0.638 |

The improvement over nightly predates learned selection. Against selective, the three-way selector tied Studio F1 on every fit and changed Vigil recall by −0.04 percentage points (95% interval −0.57 to +0.46). Six-way transfer changed Vigil recall by +0.70 points (−0.14 to +1.86). The fixed emitter gained 1.43 points (+0.06 to +2.80) with higher false alerts and cost. The light exit warrants a fresh comparison. No tested learned selector improved both accuracy and speed reliably.

The small selector estimates teacher log-probability gain over local processing for local, single-emitter and dense options. The larger bank adds nearest, ring and a half-emitter, half-nearest mixture. It uses seven summary features shared across tasks. Transfer freezes the source selector and retains target weights and separate Vigil calibration. With two Vigil channels, ring and nearest reduce to the dense graph. Studio keeps its dense fallback near ties and on a proposed stop. This helps explain why very different routes can tie.

We checked the cohort digests, fit fingerprints and 1,024 sessions on each of three panels. Intervals enumerate the bootstrap distribution over five paired fits with test populations fixed. Timing uses 100 warm-up decisions and 1,000 measurements per fit. Actor cost excludes simulation, training, application startup and rendering. Python overhead and host contention limit extrapolation to native inference.

## BBK board play and search

The six neural arms used 864 games against the planner with reversed seats and 192 neural searches. Each game cell counts wins out of 48, with draws counted separately in the evidence. Discovery V2 scores targets found out of 384 across 32 maps. The MoE comparison refits the repository recipe. Its identity with shipped tensors remains unverified.

| Policy | Classic | Control | Discovery | Discovery V2 |
|---|---:|---:|---:|---:|
| MoE refit | 23 | 25 | 8 | 237 |
| Selective full | 23 | 24 | 7 | 237 |
| Parallel | 24 | 22 | 6 | 237 |
| Local | 23 | 24 | 5 | 237 |
| Pruned | 23 | 25 | 6 | 237 |
| Learned | 22 | 24 | 8 | 237 |

The learned selector chooses full, pruned or local relations from visible features. Every paired win interval against MoE and selective touched or crossed zero. Learned p95 wall times were 3.84, 3.77, 3.85 and 4.71 ms in table order, compared with 3.01, 2.94, 2.94 and 3.41 ms for MoE. These include worker communication. All 288 Classic visibility and replay checks passed.

The Discovery V2 adaptive heuristic found **309 targets**, 72 more than each neural arm. None of the 1,417 training records distinguished the graphs by teacher correctness. The learned policy always pruned in this mode. Changing the training objective or search policy deserves priority over adding graph variants.

Leaving each target mode out of selector training changed teacher matches relative to full by −3 of 1,186 in Classic, +4 of 867 in Control, +10 of 2,758 in Discovery and zero of 1,222 in V2. This measures imitation transfer with a shared backbone. It does not establish a gameplay gain.

## What the cloud represents

A central pulse prepares only active neighborhoods. Subsequent activity begins at the relevant local source. In the interactive study, the three recorded examples illustrate all-peer, nearest and disconnected decisions with Bridges, Iris and Islands blends. The mapping is a design choice. The learned variables are message permissions and evidence filters. No experiment trained a particle shape or measured an effect of the animation on accuracy.

**Next experiment.** Train a cheap first-stage test for whether peer information can change a decision enough to justify its cost. Preserve the current path by default. Reconsider the graph when evidence arrives that contradicts the current result or connects previously separate groups. Evaluate that policy on unseen investigations, with missed alerts, verified roles and eventual task utility as explicit objectives.

## Research context

[Franceschi et al., ICML 2019](https://proceedings.mlr.press/v97/franceschi19a.html) study discrete graph structure learning. [Chen, Wu and Zaki, NeurIPS 2020](https://proceedings.neurips.cc/paper/2020/file/e05c7ba4e087beea9410929698dc41a6-Paper.pdf) study iterative graph and representation learning. Fleetworks uses a bounded menu of permitted graphs to preserve evidence restrictions and compare costs. These studies motivate the question. The numbers here are from Fleetworks runs.

## Reproduce

See [board setup and analysis](topology_board.md), [lab protocol](topology_labs.md) and [pilot dependencies](README.md). Run from the repository root with the same trainer and board source as the parallel study. The bank runs after the initial pilot. The opening survey is a follow-up to the first lab comparison. Both original panels become development data for the new confirmation.

```sh
set -eu
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
p=tools/layered
out=.agent-scratch/topology
trainer=.agent-scratch/target/release/bbk-trainer
mkdir -p "$out"
git archive 672dc55b019726ea8f7d7f5a6d91d09ce22404a3 tools/rl-pilot | tar -x -C .agent-scratch
python3 "$p/topology_tests.py" -v
for task in workstation vigil; do
  python3 "$p/topology_eval.py" "$task" --out "$out"
  python3 "$p/topology_eval.py" "$task" --out "$out" --nightly .agent-scratch/tools/rl-pilot
done
python3 "$p/topology_transfer.py" "$out" 31 47 59 71 89
python3 "$p/topology_summary.py" "$out"
python3 "$p/topology_bundled.py" studio --trainer "$trainer" > "$out/bundled-studio.json"
python3 "$p/topology_bundled.py" vigil > "$out/bundled-vigil.json"
labs=.agent-scratch/topology-labs
# Complete the original lab protocol before these three steps.
python3 "$p/topology_opening.py" "$labs"
python3 "$p/topology_confirm.py" "$labs"
python3 "$p/topology_intervals.py" "$labs/confirmation"
```

Pilot fit seeds are 31, 47, 59, 71 and 89. Selector training uses 2,048 ordinary episodes per fit at offsets 680000 and 780000 respectively. Calibration uses 181101. Shifted tests use 591621–591623. The Vigil challenge seeds are 781901 and 781902. Studio uses case ranges 71000–71799 and 73000–73799. Confirmation uses lab offsets +1200 and +1300 with the original three backbone fits and 48 examples per family per panel. A saved investigator cache can replace refitting only if every required weight and router check passes.
