import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import torch

from features import Frame, build_frame
from runner import TCN_HISTORY, VARIANTS, WIDTH, FusedTemporal, Policy, load_training, pass_sequences


def decision(x, game=0, observer="P1-K1", turn=0):
    actor = {
        "id": observer,
        "cell": [x, 2],
        "kind": "knight",
        "team": "P1",
        "health": 7,
        "shield": 0,
        "ap": 2,
        "alive": True,
        "fright": "none",
        "free_steps": 0,
    }
    return {
        "event": "decision",
        "game": game,
        "actor_route_steps": 10 - x,
        "observation": {
            "ruleset": 4,
            "unit": actor,
            "units": [actor],
            "bombs": [],
            "board": {
                "mode": "control",
                "hour": turn % 24,
                "completed_turns": turn,
                "sight_radius": 4,
                "control_zone": [[9, 2]],
                "scores": [1, 0],
                "structures": [[[6, 2], [6, 3]]],
                "visible_cells": [[x, 2], [x + 1, 2]],
                "known_cells": [[x, 2], [x + 1, 2]],
                "last_seen": [],
            },
        },
        "actions": [
            {"kind": "end_turn", "cell": {"x": x, "y": 2}, "ap_cost": 0, "route_steps": 10 - x},
            {"kind": "move", "cell": {"x": x + 1, "y": 2}, "ap_cost": 1, "route_steps": 9 - x},
        ],
    }


def collate(rows):
    return Frame(*(torch.stack(items) for items in zip(*(build_frame(item) for item in rows))))


class PolicyTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def test_candidate_order_and_training_metadata_do_not_change_ranking_inputs(self):
        original = decision(3)
        reversed_actions = {**original, "actions": original["actions"][::-1], "teacher": 0, "forced": True}
        for variant in VARIANTS:
            with self.subTest(variant=variant), torch.no_grad():
                torch.manual_seed(42)
                policy = Policy(variant)
                first, _ = policy(collate([original]), 1)
                reversed_logits, _ = policy(collate([reversed_actions]), 1)
                torch.testing.assert_close(first[:, :2].flip(1), reversed_logits[:, :2])
                self.assertTrue((first[:, 2:] < -1e8).all().item())

    def test_temporal_training_chunks_agree_with_online_causal_inference(self):
        rows = [decision(2 + turn % 4, turn=turn) for turn in range(16)]
        future = deepcopy(rows)
        future[-1] = decision(9, turn=15)
        for variant in VARIANTS[1:]:
            with self.subTest(variant=variant), torch.no_grad():
                torch.manual_seed(42)
                policy = Policy(variant)
                full, _ = policy(collate(rows), len(rows))
                future_logits, _ = policy(collate(future), len(future))
                torch.testing.assert_close(full[:-1], future_logits[:-1], atol=2e-6, rtol=1e-5)
                for width in (1, 8):
                    state, pieces = None, []
                    for start in range(0, len(rows), width):
                        chunk = rows[start:start + width]
                        logits, state = policy(collate(chunk), len(chunk), state)
                        pieces.append(logits)
                    torch.testing.assert_close(full, torch.cat(pieces), atol=2e-6, rtol=1e-5)
                    if isinstance(policy.temporal, FusedTemporal):
                        gru_state, tcn_window = state
                        self.assertEqual(gru_state.shape, (1, 1, WIDTH))
                        self.assertEqual(tcn_window.shape, (1, TCN_HISTORY, WIDTH))

    def test_variant_backbones_are_identical_and_each_active_layer_gets_gradients(self):
        params = None
        for variant in VARIANTS:
            with self.subTest(variant=variant):
                torch.manual_seed(42)
                policy = Policy(variant)
                shared = {key: value for key, value in policy.state_dict().items() if not key.startswith("temporal")}
                if params is None:
                    params = shared
                else:
                    for key in params:
                        torch.testing.assert_close(params[key], shared[key], rtol=0, atol=0)
                rows = [decision(2, turn=1), decision(3, turn=2)]
                logits, _ = policy(collate(rows), len(rows))
                torch.nn.functional.cross_entropy(logits, torch.tensor([0, 1])).backward()
                if isinstance(policy.temporal, FusedTemporal):
                    temporal = (policy.temporal.gru, policy.temporal.tcn, policy.temporal_query)
                else:
                    temporal = (policy.temporal,)
                for layer in (policy.spatial, policy.graph, policy.scorer, *temporal):
                    if layer is not None:
                        self.assertTrue(any(param.grad is not None and param.grad.abs().sum() > 0 for param in layer.parameters()))

    def test_fused_temporal_trains_across_multiple_chunks(self):
        rows = [decision(2 + turn % 4, turn=turn) for turn in range(17)]
        labels = torch.tensor([-1] + [turn % 2 for turn in range(len(rows))])
        frames = collate([rows[0], *rows])
        torch.manual_seed(42)
        policy = Policy("cnn-gnn-gru-tcn")
        optimizer = torch.optim.AdamW(policy.parameters(), lr=0.002)
        stats = pass_sequences(policy, frames, labels, [[list(range(1, len(rows) + 1))]], optimizer)
        self.assertEqual(stats["decisions"], len(rows))

    def test_training_groups_unit_histories_and_masks_forced_choices(self):
        first = {**decision(3), "teacher": 1}
        other_unit = {**decision(6, observer="P1-K2"), "teacher": 0}
        forced = {**decision(4), "teacher": 0, "forced": True}
        lone = {**decision(5, game=1), "teacher": 0, "actions": first["actions"][:1]}
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "decisions.jsonl"
            path.write_text("\n".join(json.dumps(item) for item in (first, other_unit, forced, lone)), encoding="utf-8")
            _, labels, sequences = load_training(path)
        self.assertEqual(labels.tolist(), [-1, 1, 0, -1, -1])
        self.assertEqual(dict(sequences), {(0, "P1-K1"): [1, 3], (0, "P1-K2"): [2], (1, "P1-K1"): [4]})


if __name__ == "__main__":
    unittest.main()
