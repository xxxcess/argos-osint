# Kingdoms and Infil research benchmark

This is an offline, paired simulation experiment, not a production BBK
game mode or a qualification of native Workstation/Vigil. No live datasets,
device traffic, personal information, or installed application changes are
used. A positive result is evidence for the simulation hypothesis only.

## Hypothesis and fixed comparison

Kingdoms represents a static dataset as candidate analytical checks (field,
partition, linkage, missingness). Infil represents buffered activity summaries
arriving over observation windows, where checks may be delayed, ambiguous or
have weak attribution. Both expose public noisy cues and group membership;
a check returns one verified outcome. WAIT advances Infil without a probe;
STOP terminates an episode. There are 8–10 potential probes and a budget of
4–6 non-stop actions. Coverage is not the objective. The simulator owns
labels; there is no hidden outcome field in the public candidate, and the
supervised oracle is callable only on train episodes.

The same train trajectories (including non-teacher actions) feed three
trainable arms. Each MoE head starts from the exact newly packaged hybrid
checkpoint; its CNN, GNN, GRU and TCN stay frozen. The generic adapter maps
the shortlist to coordinates and observed history; rich observations add
continuous semantic cue channels and observed group edges. Both train the
same number of epochs on the same decisions, with the same optimizer and
head dimensions. A semantic MLP receives the public candidate cues as a
simpler alternative, not a parameter-matched architecture comparison.
The STOP/WAIT choices are represented explicitly; the representation is
research-only and does not change the game's runtime or worker protocol.

Evaluation includes original packaged MoE, generic trained MoE, semantic
trained MoE, semantic MoE with memory reset on each decision, cue-only MLP,
random, systematic, domain cue and adaptive controls. Each runs from a new
episode from the same held-out scenario. The reset-memory arm is a diagnostic
ablation, not independently retrained. 20 train and 24 held-out episodes
per family, 6 families per domain, independent domain/split seeds; held-out
profiles share the generator's underlying assumptions but add confounders
and noise. No training or threshold selection on held-out outcomes.

Report total and feasible recall, hits per probe/work, false probes, null
no-probe and stop behavior, first-hit timing, CPU p95, paired hits
wins/ties/losses and descriptive paired-bootstrap intervals. Treat null and
delayed evidence separately. The model may lose to simpler controls.
The synthetic cue profiles are designed distributions, not raw-data
extraction. No claim of causal inference, real-world monitoring accuracy,
information-gain optimality, or visual-product utility follows directly.

## Reproduce

The existing BBK neural comparison workflow fits and benchmarks the packaged
hybrid MoE and validates its checksums before/after running:

```sh
python tools/bbk-trainer/neural/two_labs_benchmark.py \
  --checkpoint /path/to/workstation-models/models/bbk/fleetworks-moe.pt \
  --source "$(git rev-parse HEAD)" --output /path/to/research-output
```

Use the workflow's pinned CPU PyTorch. Exact source and checkpoint digests,
training details, per-episode records and paired comparisons are stored in
`two-labs-benchmark.json` and summarized in `BBK_TWO_LABS_RECEIPT`.
Candidate checkpoints are separate research outputs; do not install them.
