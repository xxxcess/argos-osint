# Mirrored BBK Classic development run

The learned policy recorded 101 wins, 5 draws and 94 losses against Planner across 100 held-out positions, playing each side once. No match reached the turn limit. With draws worth half a point, the score was 51.75%. The paired 95% bootstrap interval was 47.50% to 55.75%. This does not establish superiority.

The benchmark replayed each match from its seed, roster and rules. All 20,149 commands replayed with matching events and final states. The engine rejects illegal choices. The benchmark also compared public observations, ordered legal candidates, worker input bytes and action mappings after changing private counters, hidden enemy health and hidden bomb presence where available. The counterfactual checks detected no differences. Reads without observable effects and other private memory remain outside these checks. BBK-2 stays open.

Use the audit instructions in tools/bbk-trainer/README.md with the pinned development checkpoint below. The Classic and Control schedule used 200 pairs at seed 79013. Only the Classic half counts here. For the exploratory interval, average the two seat scores for each Classic start in schedule order. Use Python random.Random(79013) to draw 10,000 samples of 100 starts with replacement via choices. Sort the sample means and take zero-based indices 249 and 9749.

The benchmark code revision differs from the ledger's development snapshot. No ledger pass is based on this comparison.

```json
{
  "gate": "BBK-2",
  "status": "pending",
  "seed": 79013,
  "ruleset": 4,
  "variant": "cnn-gnn-gru-tcn",
  "planner_version": 2,
  "classic_pairs": 100,
  "classic_matches": 200,
  "classic_outcomes": {
    "wins": 101,
    "draws": 5,
    "losses": 94,
    "turn_limits": 0
  },
  "max_unit_turns": 300,
  "max_actions_per_unit_turn": 12,
  "strict_choices": true,
  "classic_replay": {
    "matches_checked": 200,
    "commands_replayed": 20149,
    "events_compared": 51987,
    "visibility_decisions": 20149,
    "hidden_mutations": 38976,
    "replay_divergences": 0,
    "visibility_divergences": 0
  },
  "pending_evidence": [
    "hidden_state_reads"
  ],
  "report_sha256": "b0881d3fcebadbd735c8800fe4577986a21f2f4352820b821ccd0497815c14d0",
  "benchmark_revision": "1abff276fb9293f808d492430f607ece768b0632",
  "training_revision": "85cfeb0c3feb1024dd8510aeaa67a8b29656987d",
  "checkpoint_sha256": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92"
}
```
