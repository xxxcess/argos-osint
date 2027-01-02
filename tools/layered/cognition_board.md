# Six-cue observer on BBK V4

## Protocol fixed before evaluation

Use the existing [board checkpoints](board.md) and hashed teacher exports
from [the topology experiment](topology_board.md). Retain greedy choices,
one GRU and temporal-convolution history per observing unit, and the full
hybrid scorer in every arm. Compare the primary MoE refit, layered full
graph, layered local, alternating, learned static, and learned observer.
Local skips both typed message reductions and uses the self-only block of
each frozen graph projection. Full and local otherwise share the same
inputs and weights. Each decision takes exactly one path.

Use six public scalars. Three summarize action count, relational density
and known-board fraction. Two measure absolute innovations in action count
and relational density against the unit's running expectations. The last
is the previous choice's normalized softmax entropy. Initialize innovations
and previous uncertainty at zero. Update expectations with a quarter of
the new value. Compare the learned observer against a separate static fit
using the first three scalars. This compresses the routing decision only.
The shared policy still sees the full permitted observation.

Fit ridge with penalty 10 on 48 training games and 32 V2 training searches
using only genuine choices. The signed label is full teacher agreement minus
local agreement. Both paths start from the same incoming full-graph history.
Freeze a separate median training score cutoff for each learned arm to
target half the genuine choices globally. Use full at or above cutoff.
Alternating uses full first and then alternates on genuine decisions per unit.
All conditional arms choose local on forced steps, updating both histories.
No held-out tuning.

Evaluate one panel of 12 fresh starts per mode with both seats against the
planner (seed 234679), plus 16 V2 maps, four per family and at most 64
actions per map (seed 613753). Compare wins, recall, switches, full-path
fraction and CPU including observer overhead. Report paired bootstrap
intervals with 4,000 draws over starts or family-stratified maps.
Separately measure teacher agreement on 24 fresh training-pool games
(seed 234683) and 12 V2 searches (seed 613757), updating each arm's own
history. No installation changes or qualification.

## Supplemental diagnostic on the teacher panel

On each genuine observer choice only, evaluate the other path offline from
the exact same incoming recurrent state, discarding the alternative state.
Compare teacher agreement on frames where only one path was correct.
Also compare mean normalized output entropy on teacher matches and misses.
This is a one-decision diagnostic. It changes neither execution nor timing
in the primary engine runs.

## Reproduce

With CPU PyTorch and a release trainer, use the completed [board](board.md)
and [topology](topology_board.md) directories, including the two original
local training JSONL files. Start in the repository root with a fresh output
directory. Keep one thread.

```sh
export OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1 OMP_NUM_THREADS=1
trainer=.agent-scratch/target/release/bbk-trainer
source_dir=.agent-scratch/board
prior=.agent-scratch/topology-board
out=.agent-scratch/cognition-board
mkdir -p "$out"
python3 tools/layered/cognition_board_tests.py -v
python3 tools/layered/cognition_board_fit.py "$trainer" "$source_dir" "$prior" "$out"
python3 tools/layered/cognition_board.py "$trainer" "$source_dir" "$out"
python3 tools/layered/cognition_board_probe.py "$trainer" "$source_dir" "$out"
python3 tools/layered/cognition_board_report.py "$trainer" "$source_dir" "$out"
```

The controller receives legal count scaled from 1–12 to 0–1, the number
of observed, remembered, nearby and target edges scaled as n/(n+10),
the known fraction of board cells, two absolute residuals on the first
two quantities, and the previous legal softmax entropy divided by the
log of the legal count. Forced single choices have zero entropy. The
expectations and last entropy are private per unit and reset each game.
The full graph uses two typed reductions. The local path skips both
neighbor products and evaluates each projection on its self columns.
Both use the same observation builder, board CNN, temporal memory,
scorer and legal mask. The offline worker holds a copy for local execution,
so reduced graph calls alone imply no reduction in resident memory.

The report checks observation chronology, predicted scores, conditional
paths, decision counts, paired starts, seat reversals, Classic replays and
map identities. The compressed traces store mode, game, unit, legal count,
genuine-choice flag, full-path flag, zero-based action index, action kind,
cue vector, score, normalized entropy and thread CPU nanoseconds. Fields
unneeded by an arm are null. The file `replay.json` contains the first
observer unit to change paths in each task, or the first observed unit
when no path changes. The score estimates one-step teacher benefit in
training. Its sign alone does not route execution. The cutoff and
genuine-choice flag are both required.

## Results on the frozen panel

The observer used full graph messages on 48.6% of board decisions.
Its mean CPU time per decision was 1.4% higher than always using the
full graph. It also won one fewer game. The confidence intervals are wide
enough to leave both a gain and a loss plausible. Keep this worker offline.

| Arm | Classic wins / 24 | Control wins / 24 | Discovery wins / 24 | Wins / draws / losses | V2 targets / 192 |
| --- | --- | --- | --- | --- | --- |
| MoE refit | 9 | 12 | 5 | 26 / 17 / 29 | 143 |
| Full | 9 | 12 | 4 | 25 / 18 / 29 | 143 |
| Local | 8 | 11 | 4 | 23 / 15 / 34 | 143 |
| Alternating | 9 | 11 | 4 | 24 / 15 / 33 | 143 |
| Static | 8 | 11 | 5 | 24 / 15 / 33 | 143 |
| Observer | 9 | 11 | 4 | 24 / 17 / 31 | 143 |

Observer win-rate differences in percentage points, with paired 95%
intervals, were −1.39 [−6.94, +2.78] versus full, −2.78 [−6.94, 0]
versus MoE, 0 [−4.17, +4.17] versus static, 0 [0, 0] versus alternating
and +1.39 [−2.78, +5.56] versus local. The bootstrap preserves both seats
and the mode mix. It describes one fit across these starts without correcting
for multiple comparisons. A zero-width interval means identical paired
win counts across these sampled starts. All 144 Classic replay and visibility
checks passed. No game was truncated. Each arm recorded one Classic engine
decision above 750 ms. The MoE refit may differ from installed tensors.

| Arm | Board full share | Full share on genuine choices | Path changes / transitions | Mean CPU ms | p50 / p95 CPU ms |
| --- | --- | --- | --- | --- | --- |
| MoE refit | 100% | 100% | 0 / 4,532 | 1.888 | 1.676 / 2.834 |
| Full | 100% | 100% | 0 / 4,544 | 1.784 | 1.619 / 2.736 |
| Local | 0% | 0% | 0 / 4,577 | 1.842 | 1.537 / 3.081 |
| Alternating | 44.1% | 50.9% | 3,976 / 4,591 | 1.749 | 1.464 / 2.578 |
| Static | 55.3% | 63.9% | 1,336 / 4,467 | 1.763 | 1.633 / 2.514 |
| Observer | 48.6% | 56.1% | 1,340 / 4,446 | 1.809 | 1.588 / 2.938 |

A transition is any observation after the first for a unit within a game.
Both learned gates used 50.01% full on genuine training choices. This
global cutoff allowed variation in held-out workloads. CPU time covers
the worker thread from input validation through cue assembly, inference,
uncertainty and legal choice, excluding startup, IPC and trace serialization.
Sequential arms shared a loaded host. Timing differences can reflect
contention and different game trajectories. The file `summary.json`
includes per-mode CPU and engine timing.

### What the compressed signals explain

Training contained 6,033 genuine choices. Full alone matched the teacher
142 times, local alone 44 times. Every V2 training pair tied. On the new
teacher panel, most actions likewise gave no evidence for preferring
either graph. When only one path matched the teacher from the observer's
current history, the gate chose it on 82 of 101 board frames. Always
using full at those same points would match 78. This comparison freezes
the incoming history and cannot predict the result of a different rollout.

| Teacher matches | Classic / 667 | Control / 436 | Discovery / 1,469 | V2 / 558 |
| --- | --- | --- | --- | --- |
| MoE refit | 644 | 419 | 1,458 | 262 |
| Full | 643 | 417 | 1,456 | 262 |
| Local | 628 | 396 | 1,446 | 262 |
| Alternating | 637 | 407 | 1,453 | 262 |
| Static | 643 | 413 | 1,457 | 262 |
| Observer | 647 | 416 | 1,456 | 262 |

On the three board modes, current normalized action entropy averaged
0.018 on the observer's 2,519 teacher matches and 0.320 on its 53 misses.
The current entropy becomes available only after choosing a path. The
observer can use it on that unit's next decision. Low entropy was less
informative in V2, averaging 0.019 on matches and 0.021 on misses.
No V2 teacher frame favored either path. Despite this, the observer spent
62.6% of its 773 V2 decisions on the full graph and averaged 1.910 ms
of CPU per action versus 1.707 ms for fixed full. The adaptive search
control found 150 targets versus 143 for every neural arm. The results
give no evidence that board confidence transfers to hidden-target search.
