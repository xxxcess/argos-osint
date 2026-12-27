# Shared reasoning experiments

Offline research against the trainer and saved regression panels. No monitoring, runtime policy changes, UI integration or weight installation. Use a fresh output directory from the repository root.

```sh
bash tools/reasoning/run.sh .agent-scratch/reasoning-run
```

Tested on Linux x86_64 with the pinned Rust toolchain, Python 3.12.16, CPU PyTorch 2.16.0 and NumPy 2.3.5. The runner uses the repository trainer and synthetic or repository evaluation data. It writes local research checkpoints and observation traces. Keep them outside release packages. Inspect audit.json, labs.json, equal-work.json, studio.json, vigil.json and the reforward reports alongside the raw match records. The default PR checks do not run this entire lab.

## Decision contract

Each adapter supplies an eligible prefix of actions, optional read-only evidence nodes, domain priorities, and directed edges. A receiver reads its own previous value and only the supplied neighbors. The immutable starting values and the previous vector are separate. Calls have no shared evidence state. Callers own authorization, observation cutoffs, memory, legal actions, verification and stopping. A score is a relative priority. It confers no authority to act.

- Current selects the incumbent. BBK uses the unchanged worker. Studio checks every choice against Rust. Vigil checks the frozen counts. Two-Labs replays the first page against its reference evaluator.
- Repeat smooths model scores over adjacent nodes with scalar soft attention. A separate reforward control runs three recurrent evaluations on the same observation, committing only the first state in BBK and Two-Labs. Vigil repeats the focus frame in private GRU state. Studio is stateless and repeats its entire scorer three times, checking identical receipts.
- Native uses a Rust subprocess for synchronous maximum propagation over adapter priorities. Written implements that same operation as a sparse, tied hard-attention head. Query reads a constant, key and value read the previous state. A fixed linear readout uses 65% initial value and 35% attended value. Stop at exact equality or three rounds. This is a small programmed block inspired by [looped weight-space programming](https://arxiv.org/abs/2612.41432), not a reproduction of its full maze transformer.
- Hybrid combines 55% original model score with 45% written result. Each input channel is independently min-max scaled over the full graph. Constant channels map to zero. Flat removes edges while retaining the same features, support nodes and weights. No mixture coefficients were tuned on the replay.

A global maximum over selectable nodes cannot be displaced by hard max propagation alone when every node is selectable. Evidence-only nodes can change that result. The blend can change relative gaps. With two distinct neural scores and only two nodes, the scaled leader cannot lose under this blend. A missing candidate cannot be recovered.

## Run on nightly fcd30a5adfba21182620624c1aaddbc8f5831fb4

The BBK primary pack was refitted using the repository's seed-42 encoder and frozen-encoder hybrid head recipe, 96 games and eight epochs per stage. The fitted checkpoint SHA-256 was 90901dfb2f761a3dd985899921bd54622e7d3e5f5e109e9a487c9323dd785e2b. The Two-Labs semantic scorer was refitted on 240 training scenarios. These are reproducible recipe comparisons, without a claim of byte parity to an installed Venture package. Studio and Fleetworks Vigil use the checked-in v1 checkpoints. Checkpoint file hashes can vary by serialization environment.

### BBK

Both seats on 72 starting boards, then 108 additional starts on a fresh seed for current, native and hybrid. Equal numbers of 2v2 and 3v3 starts per mode. Official rules and caps remain fixed. Win counts below are against the same deterministic planner, 120 games per mode across both runs. The last column is a separate direct hybrid versus MoE matchup, in wins, draws, losses.

| Mode | Current | Native | Hybrid | Direct W/D/L |
| --- | ---: | ---: | ---: | ---: |
| Classic | 59 | 44 | 54 | 51/5/64 |
| Control | 47 | 75 | 45 | 47/21/52 |
| Discovery | 17 | 16 | 22 | 18/88/14 |

The direct margins include zero in each seed's paired 95% bootstrap interval for every mode. Do not declare a competitive winner. The initial overall worker p95 round trip increased from 2.308 to 3.376 ms with the hybrid. Confirmation measured 2.951 and 3.039 ms. Concurrent jobs, Python startup, graph preparation and IPC affect timings. Work caps are equal, compute cost varies.

Discovery V2 used 64 and 128 held-out boards, four balanced layouts and 12 hidden targets per board. Recovery by 12/24/60/120 actions comes from the recorded detection times. At 120 actions the baseline and hybrid both found 724/768 and 1,482/1,536 targets. Native found all targets on both seeds, averaging 61.67 and 64.80 actions versus 98.66 and 95.09 for current. Written and native matched on the first seed. The additional search controls are in the raw reports.

### Kingdoms and Infil

Each domain starts with 144 held-out episodes per policy. The extended scenario carries the recurrent state across 2, 5 or 10 distinct pages of the same family. Local action IDs and evidence reset each page. STOP ends only that page. Longer streams are an out-of-training-distribution stress, not ten times the legal budget on one page.

| First page | Current hits / work | Flat | Hybrid | Native | False stops, current to hybrid |
| --- | ---: | ---: | ---: | ---: | ---: |
| Kingdoms | 140 / 259 | 220 / 393 | 230 / 416 | 267 / 604 | 103 to 55 |
| Infil | 139 / 257 | 248 / 455 | 244 / 464 | 312 / 669 | 102 to 62 |

Secondary ranking check on a fresh seed, 288 cases per domain. Mask voluntary STOP for three steps, charge WAIT one unit, then end the episode. Hits in 864 work units show the effect of ranking under equal spend.

| Domain | Current | Repeat | Native | Written | Flat | Hybrid |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Kingdoms | 397 | 394 | 429 | 429 | 453 | 439 |
| Infil | 348 | 324 | 443 | 443 | 418 | 414 |

### Dataset Studio and Vigil

Studio uses the Rust field audit before Embedded fallback. Field proposals below cutoff have censored scores and tie with abstention. The hybrid can override these abstentions. Usefulness requires verification and the intended task and field roles. Across 200 synthetic schemas at 257, 514, 1,285 and 2,570 rows, default K1 yielded 80 useful selections for both arms. Wrong selections rose from 120 to 203. No K1 table had a shared-field edge. K3 expanded proposals yielded 81 to 84 useful selections and 127 to 201 wrong selections. All arms abstained on seven eligible real snapshots and four controls. One 168-row snapshot was excluded.

Vigil uses authorized synthetic replay only. The neural rank comparison preserves the existing WAIT gate. Standalone fact policies use their own WAIT priority. The hybrid improved acceptable action selection from 1,383 to 1,472 of 1,600 legacy cases and from 2,861 to 2,990 of 3,456 open challenges. Flat made identical choices. Missed actions stayed at 23 and 124. At 320 previous arrivals neither the baseline nor the hybrid recovered any of 128 expected links. A separate 64 KiB summary let the rule arm recover 64. This measures action choice on synthetic data. It does not demonstrate detection accuracy, attribution or transfer.

## Decision

Keep the incumbents. Evaluate routing by task and independent stopping on new panels. The strongest results here are domain-specific. Shared edges added no consistent advantage over a flat blend. Scores use open regressions, one neural fit, and experimental heuristics. The audit reports paired bootstrap means and 95% percentile endpoints by starting board, map or scenario. These intervals exclude training variation and do not correct for multiple comparisons.
