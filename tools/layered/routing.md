# Selective Studio and Vigil decisions

This is an offline experiment on the [pilot simulators](../rl-pilot/README.md).
It runs no security action, observes no user device and replaces no native model.
See the [separate adaptive review experiment](review.md) for frozen Studio tables.

## Conditional execution

[DualExit](routing.py) encodes the public input for each Studio lens or Vigil
activity channel. Every step updates a causal GRU per node before any graph
operations. The early head uses the current GRU states and their mean to score
a legal decision including STOP or defer. The optional planner builds edges
from state similarity, passes messages to neighboring nodes and predicts a
correction to the early scores. It cannot change the recurrent state. Later
steps retain history even if all earlier calls bypassed the graph.

Inference modes share one frozen parameter fingerprint per fit.

- **Light** always returns the early head's scores.
- **Always** refines every active decision.
- **Gain** preserves the earlier Studio gate for direct comparison. It
  refines rows whose predicted improvement in imitation exceeds a cutoff.
- **Selective** uses the margin guard below in Studio. Vigil continues to
  use the original gain gate and separate alert calibration.

Masking, state updates and the early head remain common. No lookahead,
privileged labels or batch-wide quota enters routing. Ended sessions with
a single legal placeholder action contribute no graph calls and are excluded
from the activation denominator.

All paths use the NumPy actor. A scalar shortcut evaluates the same
gate without constructing a feature matrix. The [tests](routing_tests.py)
check mixed-batch call sizes, causal memory, masking, active counts, matching
NumPy and PyTorch exits, and scalar/batch agreement.

## Learning and comparison

The actor sees 80 rounds of 64 simulated sessions with four updates per round.
Both exits learn the training teacher's action using cross-entropy, with
weight 0.75 for the early exit. During the first 20 rounds Studio follows the
teacher and Vigil defers for the full horizon. During the remaining 60 rounds
the full head samples its own legal actions and trains with the original
imitation objective plus clipped PPO and a value baseline. The early head
shares the encoder and memory, while direct PPO feedback uses full-head
actions. The optional planner is trained on all active rows.

The gain gate is fitted after the network freezes. Reuse the final 20 training
batches, label each active decision with the reduction in teacher log loss
between the early and full heads and fit a ridge regression with a unit
diagonal penalty. Inputs are mean GRU state, the clipped top-two legal score
gap divided by eight, its square, legal action fraction and an intercept.
The cutoff is the greater of zero and the upper training quartile of estimated
gain. Only training states set the cutoff. This in-sample estimate is a proxy
for improved imitation. Deployment utility and realized routing rates may
differ as the selected actions and state distributions change.

### Studio decision guard

Teacher loss can improve without changing a decision. It can also miss a
close call that ends the session and forfeits later findings. Studio now
asks the full head to reconsider every early STOP. For inspections and
verifications, it refines close decisions and skips the graph when the
early head is sufficiently confident.

For each frozen fit, run the full policy on 4,096 separate shifted
calibration sessions (seed 181101). On active steps record the legal
top-two score gap of the early head whenever the two heads choose different
actions. Group by proposed action family. Use the largest disagreement gap
per family, plus one logit of safety margin. If no disagreements occurred,
use one logit. Always refine families with no observations. A gap exactly
on the threshold triggers refinement. Calibration uses no hidden labels
or evaluation cohorts. The margin is an empirical guard. Future decisions
can still differ from the full policy on unfamiliar data.

The fit file records family support, disagreements and cutoffs in inspect,
verify, STOP order. A null cutoff means unconditional refinement. Each
Studio exit also records a digest over the entire greedy action sequence
per fit and panel. The summary counts matching digests against the full
policy, out of five. This checks for changed actions even when aggregate
finding scores agree.

### Comparisons

[Rerun](routing_run.py) the original nightly and PR 235 supervised MLP,
recurrent and hybrid controls, plus the earlier layered model and its
imitation and no-graph controls. The shared exits isolate the effect of
routing. Differences from the previous layered model also reflect a new
training objective and a change to where messages enter the computation.

Each of five paired fits evaluates 1,024 shifted sessions per cohort.
The original panel (181201–181203) and the earlier fresh panel
(281201–281203) are regression cases. The unseen panel (381201–381203)
uses independent draws from the same generator. Each Vigil arm
uses its own alert cutoff on seed 181101 (4,096 calibration sessions, targeting
5% of benign sessions). This alert cutoff is independent of the routing
cutoff. Test outcomes never set either threshold.

[Summary](routing_summary.py) validates seeds, hashes and exit fingerprints.
Metrics average per-cohort scores and then fit seeds. Activation pools active
decisions across fits. Each row's paired delta is selective F1 minus that
arm's F1. Intervals resample the five paired fit seeds 10,000 times, holding
cases fixed. They do not capture uncertainty in real workload composition.

CPU time covers one thread, one row per call, after 100 warm-ups. The same
first five observations of 220 shifted sessions (seed 192240, first legal
action) supply 1,000 timed calls per fit, including any absorbed placeholders.
This controlled sequence can differ from actual deployment traffic. All
panels show the same mean of per-fit timing measurements. The reference
no-graph and imitation controls run in PyTorch. Prior full, new exits and
nightly/PR 235 controls use NumPy. No energy or end-to-end claims follow.

## Reproduce

Use the [main experiment environment](README.md#reproduction) from the
repository root with the pinned nightly commit available locally.

```sh
set -eu
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
mkdir -p .agent-scratch
git archive 672dc55b019726ea8f7d7f5a6d91d09ce22404a3 tools/rl-pilot | tar -x -C .agent-scratch
python3 tools/layered/routing_tests.py -v
for task in workstation vigil; do
  for variant in nightly pilot prior routing; do
    python3 tools/layered/routing_run.py "$task" "$variant"
  done
done
python3 tools/layered/routing_summary.py
```

The eight fit files and summary are in `.agent-scratch/select/pilots`.
