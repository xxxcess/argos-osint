"""Contract tests for the Discovery V2 receipt and observation boundary."""

from copy import deepcopy
from importlib.util import find_spec
from pathlib import Path
import tempfile
import unittest

from discovery_v2_moe import (
    CONTROLS, FAMILIES, aggregate, pair_runs, paired_improvement,
    scenario_seed, validate_benchmark, validate_episode, validate_observation,
)


def sample_episode(index, *, found=2):
    return {
        "game": index,
        "scenario_seed": scenario_seed(72, index, held_out=True),
        "family": FAMILIES[index % len(FAMILIES)],
        "target_count": 4,
        "discovered": found,
        "actions": 10,
        "unique_inspected": 28,
        "traversable_cells": 100,
        "moves": 8,
        "revisits": 3,
        "detection_steps": [0, 4, 7, 10][:found],
        "termination": "all_targets_found" if found == 4 else "budget",
    }


def sample_report(*, neural_found=2):
    return {
        "schema": 1,
        "seed": 72,
        "split": "held_out",
        "action_budget": 10,
        "sensor_radius": 2,
        "episodes_per_policy": 4,
        "policies": [
            {
                "policy": name,
                "episodes": [sample_episode(i, found=neural_found if name == "neural" else 2)
                             for i in range(4)],
                **({"inference": {"decisions": 40, "p50_round_trip_us": 310,
                                  "p95_round_trip_us": 500}} if name == "neural" else {}),
            }
            for name in (*CONTROLS, "neural")
        ],
    }


def checked(report):
    return validate_benchmark(report, seed=72, games=4, budget=10)


class DiscoveryV2ReceiptTests(unittest.TestCase):
    def test_fair_pair_reports_recall_not_coverage(self):
        before = checked(sample_report())
        after = checked(sample_report(neural_found=3))
        pair_runs(before, after)
        metrics = aggregate(after["neural"][0].values())
        self.assertEqual(metrics["target_recall"], 0.75)
        self.assertEqual(metrics["mean_coverage"], 0.28)
        self.assertEqual(metrics["mean_first_target_action_when_found"], 0)
        self.assertEqual(metrics["revisits_per_move"], 3 / 8)
        paired = paired_improvement(before, after)["aggregate"]
        self.assertEqual(paired, {
            "episodes": 4, "recall_delta": 0.25,
            "more_targets": 4, "equal_targets": 0, "fewer_targets": 0,
            "mean_actions_delta": 0, "mean_revisits_delta": 0,
        })

    def test_control_drift_and_wrong_map_rejected(self):
        baseline = checked(sample_report())
        changed = sample_report()
        changed["policies"][0]["episodes"][0]["revisits"] = 1
        with self.assertRaisesRegex(ValueError, "not reproduced"):
            pair_runs(baseline, checked(changed))
        changed = sample_report()
        changed["policies"][-1]["episodes"][0]["scenario_seed"] = 2000
        with self.assertRaisesRegex(ValueError, "unexpected held-out scenario"):
            checked(changed)

    def test_stale_wrong_split_and_duplicate_fails(self):
        wrong = sample_report()
        wrong["split"] = "train"
        with self.assertRaisesRegex(ValueError, "held-out schedule"):
            checked(wrong)
        duplicate = sample_report()
        duplicate["policies"][0]["episodes"][3] = duplicate["policies"][0]["episodes"][0]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            checked(duplicate)

    def test_split_domains_differ_and_worker_action_count_matches(self):
        train = {scenario_seed(72, i, held_out=False) for i in range(32)}
        held_out = {scenario_seed(72, i, held_out=True) for i in range(24)}
        self.assertEqual(len(train), 32)
        self.assertEqual(len(held_out), 24)
        self.assertTrue(train.isdisjoint(held_out))
        altered = sample_report()
        altered["policies"][-1]["inference"]["decisions"] -= 1
        with self.assertRaisesRegex(ValueError, "every reported search action"):
            checked(altered)

    def test_metrics_bounds(self):
        for key, value in (("discovered", 5), ("unique_inspected", 101),
                           ("revisits", 11), ("detection_steps", [0, 11]),
                           ("actions", 11), ("termination", "all_targets_found")):
            with self.subTest(key=key):
                episode = sample_episode(0)
                episode[key] = value
                with self.assertRaises(ValueError):
                    validate_episode(episode, 10)

    def test_no_detection_is_not_counted_as_instant_discovery(self):
        metrics = aggregate([sample_episode(0, found=0)])
        self.assertIsNone(metrics["mean_first_target_action_when_found"])
        self.assertEqual(metrics["episodes_without_target"], 1)
        self.assertEqual(metrics["target_recall"], 0)

    def test_observation_boundary(self):
        row = {
            "event": "decision", "game": 5,
            "observation": {"ruleset": 4, "board": {
                "mode": "discovery", "control_zone": [[1, 2]],
                "known_cells": [[1, 2], [2, 2]],
            }},
            "actions": [{"kind": "move"}, {"kind": "end_turn"}],
        }
        validate_observation(row)
        for private in ("teacher", "critic_state", "hidden_targets", "target_cells", "truth"):
            with self.subTest(private=private):
                changed = deepcopy(row)
                changed[private] = 1
                with self.assertRaises(ValueError):
                    validate_observation(changed)
        leaked = deepcopy(row)
        leaked["observation"]["board"]["control_zone"].append([8, 8])
        with self.assertRaisesRegex(ValueError, "escaped"):
            validate_observation(leaked)
        training = deepcopy(row)
        training["teacher"] = 1
        validate_observation(training, training=True)
        training["teacher"] = 2
        with self.assertRaisesRegex(ValueError, "illegal"):
            validate_observation(training, training=True)


@unittest.skipUnless(find_spec("torch") is not None, "PyTorch is required for the exact adapter check")
class HybridAdapterTests(unittest.TestCase):
    def test_search_adapter_matches_original_worker_on_same_frames(self):
        # A deliberately untrained fixture checkpoint checks the exact adapter
        # ABI and recurrent-memory handling, not Discovery V2 performance.
        # Experiment evidence comes only from the real packaged model CLI.
        import torch
        from discovery_v2_moe import SearchPolicy
        from features import Frame, build_frame
        from runner import COMBINED_VARIANT, Policy, save_checkpoint, load_checkpoint

        unit = {
            "id": "test-knight", "team": "P1", "cell": [2, 2],
            "kind": "knight", "health": 10, "shield": 0, "ap": 2,
            "free_steps": 2, "fright": "none",
        }
        board = {
            "mode": "discovery", "hour": 12, "scores": [1, 0],
            "sight_radius": 2, "completed_turns": 0, "structures": [],
            "visible_cells": [[2, 2], [2, 3], [3, 2]],
            "known_cells": [[2, 2], [2, 3], [3, 2]],
            "control_zone": [[2, 3]], "last_seen": [],
        }
        row = {"event": "decision", "game": 1, "observation": {
            "unit": unit, "units": [unit], "board": board, "bombs": [], "ruleset": 4,
        }, "actions": [
            {"kind": "move", "cell": {"x": 2, "y": 3}, "ap_cost": 1},
            {"kind": "move", "cell": {"x": 3, "y": 2}, "ap_cost": 1},
        ]}
        with tempfile.TemporaryDirectory() as temporary:
            checkpoint = Path(temporary) / "adapter-abi-check.pt"
            torch.manual_seed(42)
            save_checkpoint(Policy(COMBINED_VARIANT, head="hybrid"), checkpoint, COMBINED_VARIANT)
            direct = load_checkpoint(checkpoint, COMBINED_VARIANT).eval()
            adapter = SearchPolicy(checkpoint)
            temporal = None
            for game in (1, 1, 2):
                if game != row["game"]:
                    temporal = None
                row["game"] = game
                with torch.inference_mode():
                    frame = Frame(*(tensor.unsqueeze(0) for tensor in build_frame(row)))
                    expected, temporal = direct(frame, 1, temporal)
                actual = adapter.score(row)
                self.assertEqual(actual, tuple(expected[0, :len(row["actions"])].tolist()))
            adapter.reset()
            assert adapter.game is None and not adapter.memory


if __name__ == "__main__":
    unittest.main()
