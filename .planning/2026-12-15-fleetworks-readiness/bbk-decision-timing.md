# BBK decision timing on Linux x86_64

Two local development runs at `be54c254ac1d4093f3e35ba37a11f3b7df0ee712` used the same unoptimized locked trainer, CPU PyTorch 2.8.0, frozen MoE checkpoint and AMD EPYC 9V74 host with a four-CPU quota. Follow the [mirrored benchmark procedure](../../tools/bbk-trainer/README.md#audit-the-bbk-2-classic-comparison) with OMP_NUM_THREADS and OPENBLAS_NUM_THREADS set to 1. Use the hashes below to identify the development artifacts. The trainer ran 100 Classic and 100 Control positions in both seats per run.

In both runs the learned policy exceeded 750 ms once in 10,061 Classic decisions. Planner had no overruns in 10,088 Classic decisions. The reference is the deployed worker exchange deadline. The benchmark clock includes candidate generation and worker transport. It waits for the result without enforcing the deadline. Actual timeout and fallback counts on deployed targets remain unknown.

The first memory probe returned no readings. For the repeat, sample VmHWM from /proc/PID/status every 100 ms for the trainer and its direct Python worker. These are separate observed high-water marks for the entire run. They cannot be assigned to one policy or summed to infer concurrent peak memory.

Both Classic replays matched. Counterfactual observations cannot exclude private reads with no visible effects. BBK-2 and BBK-4 remain blocked pending that check and packaged CPU measurements on all platforms. This report carries no qualification credit.

```json
{
  "revision": "be54c254ac1d4093f3e35ba37a11f3b7df0ee712",
  "trainer_sha256": "d18bdbe3f4b82199353407a6f53c0800d5246026c4d56d53601f7e1e91f2b383",
  "checkpoint_sha256": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
  "runner_sha256": "027a3020d9c08a5ced44f1b14b609e6d2a61a22c1e85119d57a80eac394e904f",
  "reports": [
    {
      "gate": "BBK-2",
      "status": "pending",
      "seed": 79013,
      "ruleset": 4,
      "variant": "cnn-gnn-gru-tcn",
      "planner_version": 2,
      "classic_pairs": 100,
      "classic_matches": 200,
      "completed_decision_timing": {
        "classic": {
          "candidate": {
            "decisions": 10061,
            "p50_us": 2398,
            "p95_us": 4883,
            "budget_us": 750000,
            "over_budget": 1,
            "within_budget": 10060,
            "at_least_99_percent": true
          },
          "planner": {
            "decisions": 10088,
            "p50_us": 55,
            "p95_us": 166,
            "budget_us": 750000,
            "over_budget": 0,
            "within_budget": 10088,
            "at_least_99_percent": true
          }
        },
        "control": {
          "candidate": {
            "decisions": 6897,
            "p50_us": 1936,
            "p95_us": 3634,
            "budget_us": 750000,
            "over_budget": 0,
            "within_budget": 6897,
            "at_least_99_percent": true
          },
          "planner": {
            "decisions": 6897,
            "p50_us": 49,
            "p95_us": 112,
            "budget_us": 750000,
            "over_budget": 0,
            "within_budget": 6897,
            "at_least_99_percent": true
          }
        }
      },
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
        "hidden_mutations": 66933,
        "replay_divergences": 0,
        "visibility_divergences": 0
      },
      "pending_evidence": [
        "hidden_state_reads"
      ],
      "report_sha256": "c9c84bac46d62ae1f9dc13e178e47fc8720cba442051b7fef006b400c703d409"
    },
    {
      "gate": "BBK-2",
      "status": "pending",
      "seed": 79013,
      "ruleset": 4,
      "variant": "cnn-gnn-gru-tcn",
      "planner_version": 2,
      "classic_pairs": 100,
      "classic_matches": 200,
      "completed_decision_timing": {
        "classic": {
          "candidate": {
            "decisions": 10061,
            "p50_us": 2310,
            "p95_us": 4888,
            "budget_us": 750000,
            "over_budget": 1,
            "within_budget": 10060,
            "at_least_99_percent": true
          },
          "planner": {
            "decisions": 10088,
            "p50_us": 54,
            "p95_us": 166,
            "budget_us": 750000,
            "over_budget": 0,
            "within_budget": 10088,
            "at_least_99_percent": true
          }
        },
        "control": {
          "candidate": {
            "decisions": 6897,
            "p50_us": 1900,
            "p95_us": 3828,
            "budget_us": 750000,
            "over_budget": 0,
            "within_budget": 6897,
            "at_least_99_percent": true
          },
          "planner": {
            "decisions": 6897,
            "p50_us": 48,
            "p95_us": 112,
            "budget_us": 750000,
            "over_budget": 0,
            "within_budget": 6897,
            "at_least_99_percent": true
          }
        }
      },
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
        "hidden_mutations": 66933,
        "replay_divergences": 0,
        "visibility_divergences": 0
      },
      "pending_evidence": [
        "hidden_state_reads"
      ],
      "report_sha256": "be8d65298e2e6c97ee38fd72d5aa5f4637bcb7b451fce726d100b0cbb299395d"
    }
  ],
  "repeat_peak_kib": {
    "bbk-trainer": 9760,
    "python": 204676
  }
}
```
