# Local BBK pack recovery

The Linux x86_64 development companion at `85cfeb0c3feb1024dd8510aeaa67a8b29656987d` committed a Classic turn using the local MoE checkpoint. I truncated only the disposable copy of its weights after shutdown. The next companion reported the staged configuration, replayed the first turn, and committed a new Planner turn with an explicit invalid-policy reason. The third companion opened the same deployment after restoration, replayed both earlier turns and used the original digest on its first new decision.

The three history hashes below refer to three distinct games. For each earlier game the comparison used that game's own original history, before and after retry. The replay flag, accepted count, revision, source and recorded decisions were checked by the repository's recovery helper.

## Reproduction and limits

1. Use the source revision above for both the trainer and Embedded companion. Build the companion with locked dependencies and Embedded enabled. Record the executable SHA-256 before running it and recheck that pin.
2. Follow the imitation and workstation pack steps of the BBK neural workflow. Use 96 training games, seed 42, eight epochs and the default five workstation seeds. Use the pinned CPU PyTorch dependency. Check each worker source against the checkout. Compute and verify the sorted pack checksum list. Keep the original weights outside the disposable workspace.
3. In a new private state root use the install and verify actions of `scripts/fleetworks_bbk_pack.py`. Use the CLI again for removal after clean shutdown. Check each returned checkpoint digest. Both the dependency check and worker load probe must pass.
4. In the disposable state use `companion`, `register`, `wait_for_moe_configuration`, `play`, `replace_scratch_checkpoint` and `verify_replay` from `scripts/fleetworks_bbk_recovery.py`. Follow its initial, corrupt and restored sequence. Pass empty bytes to the first replacement and the pinned original weights to the second. Require three process IDs, a single deployment ID and the same registration. Verify the restored pack before the third launch.

This is BBK-3 development evidence. It used a locally built executable and locally trained weights. Native bundle verification, shell-free setup, sealed model qualification and platform-specific installation remain outstanding. The Rune suite checked configured policy presentation and mixed-action Planner fallback. No neural performance conclusion follows from these tests.

## Recorded results

```json
{
  "scope": "development only, locally trained pack and raw Linux companion",
  "revision": "85cfeb0c3feb1024dd8510aeaa67a8b29656987d",
  "companion_sha256": "91729fd9d25ee63b88f3e8bb7237e8a4b554ef4cc99906912d995a3ba81dde7a",
  "pack_sums_sha256": "1c8e6c0e408b1e97bb50e68114757d9e1eac9284eed3c425c481cbe28ac6652f",
  "checkpoint_sha256": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
  "install": "installed",
  "remove": "removed",
  "cpu_torch": "2.8.0+cpu",
  "seeds": [
    42,
    137,
    2026,
    4099,
    98231
  ],
  "replay_verified": {
    "corrupt": [
      "initial"
    ],
    "restored": [
      "initial",
      "corrupt"
    ]
  },
  "phases": {
    "initial": {
      "accepted": 5,
      "turn_source": "autopilot",
      "first_decision_checksum": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
      "first_decision_fallback": null,
      "first_decision_model_version": 1,
      "history_sha256": "27e056534a1436a55a0d996ce87edd15992ad8a7dd2d2548ed7ff62aa1c93713"
    },
    "corrupt": {
      "accepted": 5,
      "turn_source": "fallback",
      "first_decision_checksum": null,
      "first_decision_fallback": "invalid_policy",
      "first_decision_model_version": null,
      "history_sha256": "82dcbeaef73f4e4f29c3643fba0bc39af8713731b1afb7d9c58c443b0efcfdc4"
    },
    "restored": {
      "accepted": 5,
      "turn_source": "autopilot",
      "first_decision_checksum": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
      "first_decision_fallback": null,
      "first_decision_model_version": 1,
      "history_sha256": "469531cdd571c70025e341959857a94c29fbf2320ab88b209270d52079403951"
    }
  }
}
```
