# Five primitives and parallel prediction

This offline experiment tests whether local evidence should retain a separate vote after graph refinement. No packaged model, production registration, alert or autopilot setting changes. The five operations describe cooperating functions within each task. There is no shared checkpoint across domains.

| Operation | Implementation |
|---|---|
| Perception | Encode only the observation available at the current decision. Respect action masks and observation budgets. |
| Memory | Carry forward causal state per session or observing unit. Studio's static sampled table model uses its existing bounded sample. |
| Association | Compare context from related nodes, typed board edges, or eligible proposals sharing fields. |
| Prediction | Produce local and associated scores for the same actions. In the pilots the full estimate includes the trained local residual connection. |
| Attention | Compare the two legal top-two margins capped at eight. Use 0.5 + 0.3 tanh((local margin − group margin) / 2) as the local weight. Forced choices split evenly. |

The weight measures relative decisiveness. It assumes similar score scales and does not measure calibrated confidence. Compare with a fixed blend before attributing a gain to attention. The pilot heads share perception and GRU state. Their residual and direct readouts can run concurrently with one persistent worker and the calling thread. The gated control must read local scores first. Board inference stacks two views into a batch with separate histories. Other adapters evaluate paths in sequence to measure decision quality without relying on thread timing.

## Findings

Results from parent 9c00849 and nightly 672dc55. Keep the existing defaults. These local CPU measurements cover controlled tasks and synthetic scenarios. They do not establish installed-app performance or real-world detection quality.

| Pilot, five refits | Nightly hybrid | Selective #236 | Direct only | Equal | Parallel | Parallel with memory reset |
|---|---:|---:|---:|---:|---:|---:|
| Studio finding F1 | 67.44% | 76.69% | 75.20% | 76.06% | 76.05% | 74.13% |
| Vigil recall | 14.70% | 49.17% | 49.97% | 49.68% | 49.65% | 33.85% |
| Vigil false alerts | 4.89% | 4.98% | 4.87% | 4.90% | 4.93% | 4.71% |

Each domain uses three shifted panels of 1,024 sessions (491621–491623) reused across fits. Mean metrics weight each panel and fit equally. The paired 95% bootstrap over the five fits holds test cases fixed. Compared with selective, the Studio F1 change was −0.65 percentage points (−0.86 to −0.41). Vigil recall changed by +0.48 points (−0.22 to +1.09). Its thresholds were independently calibrated on seed 181101. The large differences from nightly include earlier architectural changes. Resetting state is an inference ablation on trained policies.

Serial and concurrent schedules agreed on all panel scores. The median of five median single-decision wall times went from 0.33 to 0.57 ms for Studio and 0.43 to 0.60 ms for Vigil. For 1,024 rows the corresponding times were 8.21 to 8.13 ms and 5.94 to 6.22 ms. These are shared Linux runner measurements with rotating order and warm workers. Noise and concurrent workloads limit timing conclusions. Separate single-thread CPU estimates include action selection.

### Packaged artifacts and review

- Studio sampled v1 used the Rust scorer and original eligibility rules. Of 800 synthetic tables, the primary selection had 89 verified role matches, 56 wrong roles and 655 abstentions both ways. All seven public samples had no admitted proposal. Reweighting cannot recover a proposal excluded upstream. Expanded-budget graph-only scoring found 90 matches versus 86 for both incumbent and parallel.
- The checked-in Vigil v1 action model compared all retained events with a view restricted to focus matches. The new panel (76832123) yielded 2,874 acceptable actions for the incumbent, 2,878 for the blend and 2,891 for the focused view among 3,456 cases. On the existing 20261215 panel the counts were 2,861, 2,866 and 2,892. No unsupported actions occurred. These are challenge labels, separate from pilot alert recall.
- Adaptive review reused the current veto and scored useful checks. Studio selective reached 324 hits in 644 probes, parallel 322 in 646 on 240 holdout panels. Both scored 8 in 17 on eight exposed tables. Vigil tied at 802 in 1,403 on 1,600 panels.

### BBK

| Task | MoE recipe refit | Selective #236 | Local view | Parallel |
|---|---:|---:|---:|---:|
| Classic wins | 22 | 20 | 23 | 22 |
| Control wins | 19 | 19 | 23 | 22 |
| Discovery wins | 5 | 6 | 6 | 6 |
| Discovery V2 targets | 242 | 241 | 244 | 243 |

Each policy faced the engine opponent on 24 starts with seats reversed per mode, 48 games per cell. The fifth arm, full layered, reproduced selective receipts. All paired win intervals versus MoE include zero. V2 used 32 matched maps with 384 targets and 64 actions per map. Adaptive search found 311. The blend changed only 102 of 9,040 board decisions and 3 of 1,881 search decisions relative to its graph path on its own trajectories. Mean warm CPU per board decision across modes rose from 1.97 ms selective to 2.86 ms parallel. Each arm recorded one Classic over-budget event.

| Lab mode, pooled | Selective F1 | Fixed blend F1 | Parallel F1 | Selective recall | Parallel recall |
|---|---:|---:|---:|---:|---:|
| Kingdoms | 66.73% | 67.50% | 67.16% | 87.99% | 87.84% |
| Infiltration | 65.62% | 65.77% | 65.65% | 86.59% | 86.73% |

The lab adapter fits an additional local head on training receipts. It preserves WAIT, STOP, the planner and the Infil safeguard. Six policies replayed 3,456 distinct fresh and degraded episodes for 20,736 legal runs. Kingdoms saved 84 probes while losing six hits. Infil gained six hits with 12 extra probes. On degraded cases recall fell from 85.33% to 84.82% and 83.87% to 83.83% respectively. Decision CPU p95 increased 38–43% across panels. Investigate a fixed blend on new lab cases and focused Vigil evidence before adding more routing complexity.

## Reproduce

Use the [pilot environment](README.md) and [board preparation](board.md) through the initial report. Supply the verified Rust trainer and its corresponding board output directory. Keep the scratch outputs separate. Schedule runs refit and verify weights, compare panel metrics and check identical scores, states and actions in timing probes.

```sh
set -eu
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
p=tools/layered
out=.agent-scratch/parallel
trainer=.agent-scratch/target/release/bbk-trainer
mkdir -p "$out"
git archive 672dc55b019726ea8f7d7f5a6d91d09ce22404a3 tools/rl-pilot | tar -x -C .agent-scratch
for test in parallel_tests routing_tests review_tests parallel_board_tests parallel_labs_test labs_test board_select_tests board_tests; do
  python3 "$p/$test.py" -v
done
for task in workstation vigil; do
  python3 "$p/parallel_pilot.py" "$task"
  python3 "$p/parallel_pilot.py" "$task" --nightly .agent-scratch/tools/rl-pilot
  python3 "$p/parallel_schedule.py" "$out" "$task" > "$out/$task-schedule.json"
  python3 "$p/parallel_review.py" "$task" > "$out/review-$task.json"
done
python3 "$p/parallel_summary.py" "$out" > "$out/summary.json"
python3 "$p/parallel_bundled.py" studio --trainer "$trainer" > "$out/bundled-studio.json"
python3 "$p/parallel_bundled.py" vigil > "$out/bundled-vigil.json"
python3 "$p/parallel_labs.py" --output .agent-scratch/parallel-labs
for arm in moe layered selective local parallel probe report; do
  python3 "$p/parallel_board.py" "$trainer" .agent-scratch/board .agent-scratch/parallel-board "$arm"
done
```
