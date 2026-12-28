# Dynamic exploration reserves

## Scope

Experimental branch experiment/shared-resource-policy-1226 at parent 2cb88d06da52bc90a9185fe2198c57226f79a8a1. The plan is to fit allocation decisions on separate training cases, freeze the prior BBK inference prices, run paired local controls, audit budgets and receipt identity, and compare historical streams and tables separately. No production registration, native builds or release changes. The three adapters learn separate choices. This experiment does not establish transfer of a single trained policy between products.

## BBK

Use the shared allocator as the base. For each of eight repetitions per domain, generate 64 scenarios per family with training seed 1073000 + repetition. Verify disjointness from the allocator, router, ranker and evaluation sets. During a systematic training rollout, use only the first public appearance of each candidate. Fit two ridge outputs with penalty 3 using public cues, statistical score and interactions. Learn the residual of verified hit minus statistical score and the probability of a hit belonging to a sparse, delayed, drift or missingness family. Family labels enter supervised training and terminal metrics only.

Each time a shortlist opens, compute its best reserve candidate. The utility is the corrected hit estimate plus 0.35 times the priority-family hit estimate, clipping both estimates to [0,1]. Every fifth action, compare the highest reserve utility across eligible cases against the statistical choice at the head of the queue. Redirect only for an advantage above 0.025. Otherwise keep normal ranking. The WAIT gate takes precedence. This learns the value of reserving a probe. The 20% ceiling, bonus and margin are explicit design choices. When a neural router is active the comparison still uses the statistical choice so an unpurchased neural answer cannot affect selection. The policy uses no new candidate reads to select a reserve action.

- fixed75 and stat are the historical neural and statistical baselines.
- open_stat uses statistical ranking with the previous evidence reopening quote.
- reserve and dynamic use the same quote and statistical ranking with either the earlier fixed 10% heuristic or the learned reserve.
- learned, combined and dynamic_nn apply the frozen neural pricing router with no reserve, the earlier fixed 10% heuristic or the learned reserve.
- The extra cadence control holds learned scoring constant. At every tenth action it takes the highest-scoring eligible candidate without requiring a positive margin. It uses statistical ranking and the same WAIT guard in both arms. It tests a fixed schedule against the adaptive decision rule. Its separate timing pass should be compared within that pass.

Each arm uses the same rounded 75% action budget. Measure observed bytes separately because a change of case can expose a different shortlist. CPU includes screening, inference, quota selection, simulation, serialization and one median-CPU synced answer write of three verified trials. Fixture setup, model fitting and evaluator scoring are excluded. Wall time and CPU are host dependent. Retained answer sizes exclude transient arrays and model weights. Training costs are counted once per fit. A failed BBK verification is a negative probe, not a false alarm. Real tables confirm observed values directly. Only the signed stream detector issues alerts. See DYN_DRIFT.md and DYN_TABLES.md for paired designs and cost boundaries.

## Reproduction

From tools/bbk-trainer/neural use the environment and trusted checkpoint in RESOURCE_EXPERIMENT.md. The evidence bundle supplies allocator.json and learned/ with frozen router JSON and historical reference files. Alternatively regenerate them with LEARN_EXPERIMENT.md. Regenerating CPU quotes can change router choices. The measured run reused trusted ranker fits via --cache. Omit the option to train those ranks again.

```bash
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
python -m unittest -v test_dynamic test_learn test_acq test_price_policy test_resource_policy
python dyn_bbk.py --base "$CHECKPOINT" --model allocator.json --routers learned --out dynamic
python learn_audit.py dynamic --dynamic --prior learned
python dyn_control.py dynamic --model allocator.json
python dyn_drift.py --out dynamic
python dyn_tables.py --out dynamic
```

The BBK recall CSV gives paired percentage-point differences and descriptive 95% percentile intervals from 10,000 resamples of the eight repetitions per panel. Repeated tests on these same cases and historical archives are exploratory. No multiple-comparison adjustment or independent qualification set is implied.

## Measured BBK comparisons

Totals cover 32 pools per arm. All five historical controls matched their earlier answer hashes, including the ordered receipts.

| Arm | Hits / 4,449 | Recall | CPU seconds | Neural calls | Reserve actions | Negative probes | Input bytes |
|---|---:|---:|---:|---:|---:|---:|---:|
| combined | 3700 | 83.16% | 18.54 | 1516 | 692 | 3282 | 4132180 |
| dynamic | 3735 | 83.95% | 3.71 | 0 | 1003 | 3259 | 4121500 |
| dynamic_nn | 3734 | 83.93% | 17.76 | 1490 | 1014 | 3254 | 4126774 |
| fixed75 | 3673 | 82.56% | 74.93 | 7188 | 0 | 3310 | 4177853 |
| learned | 3720 | 83.61% | 18.04 | 1691 | 0 | 3261 | 4131981 |
| open_stat | 3712 | 83.43% | 2.20 | 0 | 0 | 3273 | 4130269 |
| reserve | 3692 | 82.98% | 2.57 | 0 | 692 | 3295 | 4130007 |
| stat | 3712 | 83.43% | 1.93 | 0 | 0 | 3273 | 4236991 |

| Test | stat | reserve | dynamic | learned | combined | dynamic_nn |
|---|---:|---:|---:|---:|---:|---:|
| kingdoms fresh all | 85.58% | 84.66% | 85.49% | 85.58% | 84.66% | 85.58% |
| kingdoms shift all | 80.37% | 79.82% | 80.73% | 80.73% | 80.28% | 81.19% |
| kingdoms both all | 82.97% | 82.24% | 83.11% | 83.16% | 82.47% | 83.39% |
| infil fresh all | 88.12% | 87.69% | 88.30% | 88.21% | 87.77% | 87.95% |
| infil shift all | 79.56% | 79.64% | 81.16% | 79.82% | 79.82% | 80.89% |
| infil both all | 83.88% | 83.70% | 84.76% | 84.05% | 83.83% | 84.45% |
| kingdoms fresh sparse | 91.06% | 92.68% | 90.24% | 91.06% | 92.68% | 91.87% |
| kingdoms shift sparse | 89.92% | 91.47% | 90.70% | 91.47% | 92.25% | 91.47% |
| kingdoms both sparse | 90.48% | 92.06% | 90.48% | 91.27% | 92.46% | 91.67% |
| infil fresh delayed | 91.19% | 90.75% | 90.75% | 90.75% | 90.31% | 89.87% |
| infil shift delayed | 80.54% | 81.90% | 81.45% | 80.54% | 81.00% | 79.64% |
| infil both delayed | 85.94% | 86.38% | 86.16% | 85.71% | 85.71% | 84.82% |
| infil fresh drift | 83.67% | 84.08% | 86.12% | 84.49% | 84.90% | 85.31% |
| infil shift drift | 78.67% | 78.67% | 82.22% | 76.89% | 77.33% | 81.78% |
| infil both drift | 81.28% | 81.49% | 84.26% | 80.85% | 81.28% | 83.62% |
| kingdoms fresh missingness | 86.97% | 84.87% | 86.55% | 84.87% | 84.03% | 84.87% |
| kingdoms shift missingness | 73.71% | 73.71% | 75.70% | 72.91% | 72.91% | 74.90% |
| kingdoms both missingness | 80.16% | 79.14% | 80.98% | 78.73% | 78.32% | 79.75% |

The 16 BBK reserve fits used 55,355 training observations, 6.61 CPU seconds and 15,556 serialized bytes in total. Each arm used 7,188 actions and retained 382,032 bytes across 32 answers. Dynamic statistical ranking diverted 1,003 probes, 13.95% of actions. Its recall gain over ordinary statistical ranking was concentrated in shifted Infil. Only that panel's paired interval excluded zero for this comparison.

The separate cadence control reproduced all 32 dynamic receipts. With learned scoring held constant, fixed cadence found 3,716 targets using 685 reserved probes versus 3,735 with dynamic allocation. Sparse hits were tied at 228. Drift improved from 386 to 396, missingness from 395 to 396 and delayed events from 383 to 386. The schedule comparison varies both timing and total reserve share. It does not establish the effect of timing alone.

Keep the learned policy experimental for drift. Earlier fixed exploration remains competitive for rare discovery. Runtime differences are host-specific. The pricing router did not improve aggregate BBK discovery over the dynamic statistical arm.
