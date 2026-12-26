# Six follow-up discovery experiments

This experiment uses the two-lab sources from PR #224 at
`098603363ad7dbfa2c42611569bfb319e4401621`. The comparison job retrains
the hybrid package and semantic checkpoint from the integrated checkout.
These synthetic experiments do not control installed policy selection.

## Fixed protocol

Use the freshly generated hybrid CNN/GNN/GRU/TCN package and the freshly
fit PR #224 semantic scorer from the same compare job. Verify source, file
digests and frozen encoder tensors. Auxiliary learners fit on 360 new
synthetic training episodes and calibrate on 144 additional independently
seeded episodes from the train generator. Each held-out seed contributes
24 scenarios per family, six families per domain; two seeds give 576 total
paired episodes. The earlier 288 held-out cases motivated this design and
are not used to select its parameters or fit auxiliary models. The two
new held-out seeds are fixed before inference. Different seeds share the
same synthetic generative profiles; this is not external validation.

| Mechanism | Controlled contrast |
|---|---|
| Independent stop | Same semantic ranker, native STOP vs forced budget vs supervised opportunity head. Stop if predicted feasible remaining opportunity is below 0.30. A no-probe state advances a buffered window if possible. |
| Hybrid ranking | Fixed budget with same cue-based WAIT rule; standalone cues vs 35% normalized MoE rank + 65% public cue score. Also compare ordinary semantic rank with full budget. |
| Information gain | Same hybrid graph probability ranker with modest weights for predicted next opportunity (0.10) and bounded expected peer entropy reduction (0.05), including a separate WAIT score driven by estimated arrival opportunity. This estimates marginal entropy and next opportunity using train-only group dependence and arrival counts; it is not a joint causal model or guaranteed information gain. |
| Domain memory | Same semantic checkpoint and forced budget: keep full state vs reset both histories vs reset in Kingdoms and use GRU decay 0.8 / last three TCN observations in Infil. This is a state-handling ablation, not training new temporal weights. |
| Graph specialization | Domain-specific logistic rankers with/without public group-neighbor aggregates and group-specific probe receipts. The larger graph model tests additional features and capacity together. Also compare graph vs plain probabilities inside the same MoE blend. |
| Uncertainty calibration | Positive-slope Platt scaling on separate calibration examples. On identical held-out systematic trajectories audit raw and calibrated target/opportunity probabilities via Brier, ECE, log loss and bin counts. Compare raw vs calibrated separate stop, and combined variants at the same fixed threshold. |

Combined raw/calibrated arms use graph probabilities, MoE rank, domain
memory, information forecast and independent stopping. They are prespecified
and are not cherry-picked based on held-out results. Compare against
domain-cue/adaptive controls, original MoE and prior semantic model.
Fixed-budget comparisons force continuation unless no legal probe or wait
remains. WAIT costs one action, STOP costs zero. A reported finding is a
verified probe, not predicted target status. Training or calibration labels
cannot enter held-out decisions. Audit scoring may join predicted probabilities
to truth only after an episode closes.

Report recall (all/feasible), work and efficiency, false probes, premature
stopping, null abstention, p95 CPU time, paired hit differences and descriptive
episode-bootstrap intervals. Preserve per-family/per-seed and per-episode
results; do not interpret an interval as training-seed uncertainty or correct
for multiple comparisons. The original model is one package initialization
and the specialized auxiliary models are small domain-specific learners.
Synthetic aggregate cues and their relationships are much simpler than real
tables and streams. A successful result does not demonstrate native or
visual-product readiness.

## Reproduction

Run locally from a clean checkout on Linux with CPU PyTorch 2.8.0 and
NumPy in the active Python environment. Supply a new output directory.

```sh
bash tools/bbk-trainer/neural/run_local_labs.sh /tmp/local-bbk-study
```

This builds the trainer, fits the pack and the semantic checkpoint, then
runs both studies and verifies input and output SHA-256 receipts. Keep
optional research local when hosted runners are scarce. The existing
hosted compatibility checks remain independent. The resulting
`two-lab-followup.json` includes source, exact initial/candidate/baseline
digests, training metadata, calibration artifacts, paired comparisons and
trajectories. `two-lab-followup-receipt.log` contains the compact receipt.

The auxiliary and forecast modules are dependency-free. Local Python
unit tests are possible without PyTorch; the actual MoE and tensor tests
require CPU PyTorch. None of the models are installed.

## Independent stopping confirmation

After the initial twenty-arm study the script passes
`--confirm-stopping` to the evaluator. It uses two distinct evaluation seeds and writes
`stopping-confirmation.json`. Keep the original report separate. This
candidate uses the plain calibrated probability head for ranking, with the
independent opportunity estimate for termination. A pending arrival, a
probe scoring at least 0.10, or opportunity at least 0.30 vetoes STOP.
The fixed-budget counterpart uses the same ranking and WAIT behavior.
The unchanged semantic checkpoint is a control. All episodes are simulated.
