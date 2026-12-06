# BBK policy trainer

The offline trainer builds the same BBK engine, feature encoder and inference code used by the Embedded companion. The runtime policy is a 256×128×64×1 FP32 network with 41,217 parameters. The exported file includes the ruleset and schema versions and an integrity digest.

## Reproduce calibration

```sh
python3 scripts/agent_cargo.py build --locked --release -p bbk-trainer
bbk=target/agents/release/bbk-trainer
out=.agent-scratch/bbk
"$bbk" balance --suite calibration --seeds 10 --output "$out/balance.json"
"$bbk" balance --suite varied --seeds 4 --output "$out/balance-varied.json"
"$bbk" balance --suite unequal --seeds 4 --output "$out/balance-unequal.json"
```

The calibration suite compares every equal-size roster pairing using the historical top-plan selection, fixed mirrored spawns, both initiative orders and both roster seats. Each V2/V3 comparison uses the same seeds, initial configurations and opponent styles. The varied suite rotates locked order, legal spawn depth and deterministic, randomized, offensive, defensive and sacrifice policies. Unequal rosters have their own report.

### Local V2/V3 baseline

The canonical run completed 3,280 matches per ruleset, across 82 pairings and 40 games per pairing. The engine ran with a 300-unit-turn limit.

| Measure | V2 | V3 |
| --- | ---: | ---: |
| First-player win rate in 760 mirror games | 64.5% | 63.9% |
| Descriptive 95% Wilson interval | 61.0–67.8% | 60.5–67.3% |
| Cross-mix pairings with a winner above 65% (of 63) | 32 | 46 |
| Median unit turns | 23 | 23 |
| 300-turn stalls | 0 | 0 |
| Solo Banner wins against solo Knight | 20/40 | 0/40 |
| Solo Banner wins against solo Bomber | 20/40 | 0/40 |

Both rulesets missed the 45–55% mirror first-player target. Of 46 V3 matchups with a winner above 65%, 25 also did in V2 and 21 crossed the threshold in V3. Deterministic play and repeated initial states correlate the games within a seed. The JSON report includes paired changes clustered across each seed's seats and initiative orders. The planner uses the evaluation terms of the active ruleset, so the comparison measures the combined rules and planner behavior.

In V3, 1,410 games produced 674 allied-death awards and 2,927 enemy-death awards. There were 320 deaths that rewarded multiple fields. The average first acquisition happened on unit turn 19.5 in games with an award. The highest count was six ghosts. All 158 teams with a peak of at least five ghosts won their match. Surviving longer also gives a Banner more chances to accumulate ghosts, so this association cannot quantify the mechanic's causal effect. Ghost attacks caused Frighten on 4,544 of 18,222 eligible rolls (24.9%).

The varied run added 1,312 matches per ruleset. V2 to V3 mirror first-player wins moved from 52.0% to 64.5%, cross-mix dominance from 21 to 38 pairings, median length from 38 to 25 unit turns, and stalls from two to zero. Solo Banner recorded no wins and six draws across 32 varied matchups against solo Knight or Bomber. V3 saw 122 deaths reward multiple fields. The deliberate sacrifice policy selected seven routes with a projected allied death and ghost award. Five attempts produced an allied award and four attempts came from the eventual winner.

In canonical V3 3v3 matches, combined-arms Knight–Bomber–Banner won 246 of 440 roster appearances. Bomber–Bomber–Banner won 236, Knight–Banner–Banner won 113, triple Banner won 85, triple Knight won 317, and triple Bomber won 271. Each mirror contributes two roster appearances. These results support checking the solo Banner's early pressure and Knight-heavy matchups in any future balance iteration.

The unequal diagnostic added 1,728 matches per ruleset over 108 smaller-versus-larger roster pairings. The smaller side won 425 V2 games and 498 V3 games. V2 and V3 recorded five and three stalls, with median lengths of 26 and 19 unit turns. V3 had 74 deaths that rewarded multiple fields.

## Train and evaluate

Complete the three balance suites before generating more than 1,000 games. Each episode records both players' decisions, teacher scores, ranks and the engine outcome. The training split includes explicit Knight entry, Bomber standoff, allied death, enemy scaling, overlapping fields, relocation and acquired-ghost situations. Held-out data reserves both seeds and roster pairings. Each game runs separately, and training reads candidate groups in bounded batches.

```sh
"$bbk" generate --games 10000 --rollouts 32 \
  --balance-report "$out/balance.json" \
  --balance-report "$out/balance-varied.json" \
  --balance-report "$out/balance-unequal.json" \
  --output "$out/train.bbkdata"
"$bbk" generate --split held-out --games 100 --rollouts 32 \
  --output "$out/held-out.bbkdata"
"$bbk" train --dataset "$out/train.bbkdata" --validation "$out/held-out.bbkdata" \
  --epochs 3 --output "$out/candidate-policy.bbk"
"$bbk" evaluate --model "$out/candidate-policy.bbk" --seeds 10 \
  --output "$out/qualification.json"
"$bbk" balance --model "$out/candidate-policy.bbk" --suite calibration --seeds 10 \
  --output "$out/post-training-balance.json"
```

Use `--jobs` to set the simulator's worker limit. Each worker holds one game and its bounded search tree. Generation and training use a local binary dataset. Size grows with decisions and candidate rows, so larger runs need more disk space.

For another round, pass `--checkpoint` to `generate` to mix in checkpoint decisions, `--checkpoint` to `train` to warm-start optimized weights, and `--previous-model` to `evaluate` for a head-to-head comparison. The qualification report includes held-out wins, losses, draws, stalls, action rejections, ranking latency and class results. Competitive improvement requires a positive lower 95% bound on the paired win-minus-loss score against the deterministic planner, at least ten seeds per held-out pairing and zero rejected policy actions. Review qualification and the policy-driven balance report before including weights with a release.

### Local training smoke

A one-epoch run used 22 training games across open play and all seven Banner scenarios, with 444 decisions and 3,988 route candidates. Two held-out games contributed 57 decisions for validation. The export was 164,922 bytes.

| Held-out opponent | Wins | Losses | Draws | Stalls |
| --- | ---: | ---: | ---: | ---: |
| Deterministic planner | 63 | 64 | 1 | 0 |
| Random legal route | 96 | 31 | 1 | 0 |
| Offensive | 63 | 65 | 0 | 0 |
| Defensive | 103 | 11 | 12 | 2 |

The small checkpoint completed 512 evaluation games and attempted 46,432 actions without a rejection. Ranking a decision's candidates took at most 0.401 ms at the 95th percentile across the four evaluation lanes on the local Linux host. The process peaked at about 4.8 MB RSS. The paired planner win-minus-loss interval was −10.9 to +9.3 percentage points. The checkpoint did not meet the promotion criteria.

## GitHub Actions

**BBK policy calibration and training** runs the small smoke profile on relevant pull requests. Maintainers can apply the `bbk-training` label to a same-repository PR for a full run. Once GitHub has registered the workflow on the default branch, its **Run workflow** menu also offers the smoke and train profiles, game count and rollout budget. The workflow caches build dependencies and retains the JSON receipts and candidate weights as run artifacts.
