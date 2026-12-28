# Workstation and Vigil reinforcement learning pilot

Research-only comparison initially run on nightly `e568df7f2fd39e239b26899d82a0fa87770a5949`. The offline scripts come from `b5bc32e33bf4c9cf1edee9c234560e3633182ff9`, with fitted-weight and test-cohort fingerprints added for this integration. [Policy pilot](https://github.com/xxxcess/argos-osint/pull/218)
The procedural environments exercise sequences inspired by Discovery/Control and Kingdoms/Infiltration. They are independent of the deployed models, native BBK engine, real telemetry and production Studio verifier. Classic remains untouched.

## Reproduce
Python 3.12 with NumPy 2.3.5. Run from the repository root.

```sh
python tools/rl-pilot/train_rl.py --task workstation --rounds 80 --seeds 5 --output workstation.json
python tools/rl-pilot/train_rl.py --task vigil --rounds 80 --seeds 5 --output vigil.json
python tools/rl-pilot/vigil_patrol.py --profile patrol --rounds 80 --seeds 5 --output vigil-patrol.json
```

Five arms: supervised MLP (architecture control), supervised recurrent (primary supervised control), feed-forward Double DQN, recurrent Double DQN, and hybrid recurrent (first 25% of rounds supervised, remainder Double DQN). All networks have width 32, nearly identical parameter counts within a task, and use clipped Adam gradients. The recurrent model uses causal tanh recurrence and full-episode backpropagation, not a GRU or production model. Q-learning uses epsilon-greedy behavior, replay of whole episodes, Huber loss, masked legal actions and a lagged target network. Four initial rounds collect the same randomized/oracle-assisted transitions in every arm; subsequent rounds use its own exploratory policy. Each fit trains on 80 batches of 64 episodes (5,120 sessions), with 320 optimizer updates (microbatch 64 complete trajectories), five paired seeds. Active transitions can differ because policies terminate at different times.

The Workstation task generates numeric tables and partial samples. Synthetic verification requires both an injected mechanism and full-table evidence. Only training oracle actions and rewards see latent labels. Model sees observations, constraints, retained inspection results and verification results as permitted by the simulated environment. The Vigil task generates simulated file/network activity with heterogeneous baselines, benign changes, missingness and gradual/abrupt anomalies. It may defer or issue a single descriptive informational alert. No remediation, live device monitoring, tool action, network access or data collection is performed. Its oracle uses hidden onset/type and causal visibility. This is a privileged training signal, not a deployable teacher.

Evaluation uses three common, untouched cohorts of 512 episodes per fit (one nominal, two shifted test seeds). Evaluation is greedy and does not call the training oracle or adjust the model on the tests. Report reward, verified finding retrieval, cost and completion for Workstation. Report utility, true alert recall, benign false alert rate, premature alerts, type F1, conditional detection delay and file/network slices for Vigil. Test anomaly prevalence (~45%) is intentionally high. No deployment alert rate or security guarantee follows from it. Rewards define this specific pilot's preferences and should be stress-tested separately. No model is promoted by this workflow. Keep the PR isolated.

The exact-revision **Fleetworks offline intelligence experiments** workflow runs
all five seeds and all five arms at 80 rounds per fit for Workstation, Vigil,
and both patrol objectives. A separate correlation matrix runs the eight
primary controls and fresh five-finalist follow-up on the five frozen seeds.
The independent report verifier rejects missing seeds/arms, mismatched
cohorts or budgets, inconsistent outcome counts, and any unsupported calibrated
cross-domain link or confident output with one stream wholly absent. The
full BBK curriculum job runs all 16 transfer arms on three target domains with
six shifted panels each and a matched 512-example donor / adaptation and
48/32 update budget. Kingdoms and Infiltration in this particular transfer
experiment are procedural proxies; the other three mode donors use observed
BBK windows. These experiments remain synthetic research and do not change
Dataset/Vigil production qualification or authorize checkpoint activation.
Model differences, including losses against the supervised controls and
held-out rates above calibration targets, are retained in the report.

For the patrol reward comparison, the additional training penalty applies only
to terminal missed anomalies. Both variants preserve the same Huber clipping,
policy exposure, and evaluation utility. The paired verifier measures weight
identity and the fraction of sampled terminal misses whose clipped Q gradient
is identical at costs 6 and 10. If saturation makes the objective invariant,
report that as a null ablation rather than a reward improvement. A distinct
future controlled comparison can predeclare reward scaling or a Huber delta
while keeping the remaining recipe fixed.
