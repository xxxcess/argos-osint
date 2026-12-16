import io
import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import torch

from decision_head import DECISION_FEATURES, HEADS, ROUTER_FEATURES, DecisionHead
from features import Frame, build_frame
from runner import (
    TCN_HISTORY,
    VALUE_FEATURES,
    VARIANTS,
    WIDTH,
    FusedTemporal,
    Policy,
    load_checkpoint,
    load_training,
    pass_sequences,
    save_checkpoint,
    sequence_logits,
    serve,
    training_policy,
)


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

    def test_decision_heads_skip_unselected_experts_and_backpropagate_the_route(self):
        features = torch.randn(2, 4, DECISION_FEATURES)
        context = torch.zeros(2, ROUTER_FEATURES)
        budget = []
        for kind in HEADS:
            with self.subTest(head=kind):
                head = DecisionHead(kind)
                budget.append(sum(parameter.numel() for parameter in head.parameters()))
                if kind == "dense":
                    self.assertIsNone(head.routing(context))
                    self.assertEqual(head(features, context).shape, (2, 4))
                    continue
                with torch.no_grad():
                    head.router.bias.copy_(torch.tensor([2.0, 1.0, -1.0]))
                    for index, expert in enumerate(head.experts):
                        expert[-1].weight.zero_()
                        expert[-1].bias.fill_(index + 1)
                with patch.object(head.experts[2], "forward", side_effect=AssertionError("unused expert ran")):
                    scores = head(features, context)
                indices, weights = head.routing(context)
                self.assertEqual(indices.tolist(), [[0, 1], [0, 1]])
                expected = (weights[:, :1] + 2 * weights[:, 1:]).expand(2, 4)
                if head.shared is not None:
                    expected = expected + head.shared(features).squeeze(-1)
                torch.testing.assert_close(scores, expected)
                scores.sum().backward()
                self.assertGreater(head.router.bias.grad[:2].abs().sum().item(), 0)
                self.assertIsNone(head.experts[2][-1].bias.grad)
        self.assertLess(max(budget) / min(budget), 1.03)

    def test_experimental_checkpoints_preserve_frozen_encoder_and_serve_legal_actions(self):
        rows = [decision(3), decision(4, turn=1)]
        frame = collate(rows)
        frames = collate([rows[0], *rows])
        variant = "cnn-gnn-gru-tcn"
        legacy = Policy(variant)
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory) / "base.pt"
            save_checkpoint(legacy, base, variant)
            for kind in HEADS:
                with self.subTest(head=kind):
                    policy = training_policy(variant, kind, base)
                    trainable = [parameter for parameter in policy.parameters() if parameter.requires_grad]
                    self.assertEqual(len(trainable), len(list(policy.scorer.parameters())))
                    optimizer = torch.optim.AdamW(trainable)
                    stats = pass_sequences(policy, frames, torch.tensor([-1, 0, 1]), [[[1, 2]]], optimizer)
                    self.assertEqual(stats["decisions"], 2)
                    self.assertEqual(stats["optimizer_steps"], 1)
                    for key, value in legacy.state_dict().items():
                        if not key.startswith("scorer."):
                            torch.testing.assert_close(policy.state_dict()[key], value, rtol=0, atol=0)
                    checkpoint = Path(directory) / f"{kind}.pt"
                    save_checkpoint(policy, checkpoint, variant)
                    restored = load_checkpoint(checkpoint, variant)
                    self.assertEqual(restored.head, kind)
                    with torch.inference_mode():
                        expected, _ = policy(frame, 2)
                        actual, _ = restored(frame, 2)
                        torch.testing.assert_close(expected, actual)
                    wire = "\n".join(map(json.dumps, rows))
                    replies = io.StringIO()
                    args = SimpleNamespace(checkpoint=checkpoint, variant=variant, live=False, sample_seed=None)
                    with patch("sys.stdin", io.StringIO(wire)), patch("sys.stdout", replies):
                        serve(args)
                    selected = [json.loads(line)["selected"] for line in replies.getvalue().splitlines()]
                    self.assertEqual(selected, expected.argmax(dim=1).tolist())
                    self.assertTrue(all(0 <= result < len(row["actions"]) for result, row in zip(selected, rows)))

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

    def test_gru_ablation_keeps_recent_history_when_a_contact_leaves_sight(self):
        seen = decision(3, turn=22)
        enemy = {**seen["observation"]["unit"], "id": "P2-K1", "team": "P2", "cell": [8, 2]}
        seen["observation"]["units"].append(enemy)
        remembered = decision(2, turn=24)
        for row in (seen, remembered):
            board = row["observation"]["board"]
            board.update(sight_radius=5, structures=[])
            board["known_cells"].append(enemy["cell"])
        seen["observation"]["board"]["visible_cells"].append(enemy["cell"])
        remembered["observation"]["board"]["last_seen"] = [
            {"unit": enemy["id"], "team": enemy["team"], "kind": enemy["kind"], "cell": enemy["cell"], "turn": 22},
        ]

        torch.manual_seed(42)
        policy = Policy("cnn-gnn-gru-tcn").eval()
        with torch.inference_mode():
            first, state = policy(collate([seen]), 1)
            reset_first, reset_state = policy(collate([seen]), 1, reset_gru=True)
            torch.testing.assert_close(first, reset_first)
            torch.testing.assert_close(state, reset_state)

            frame = collate([remembered])
            _, (carried_gru, carried_window) = policy(frame, 1, state)
            second, (reset_gru, reset_window) = policy(frame, 1, reset_state, reset_gru=True)
            _, (fresh_gru, _) = policy(frame, 1)
            torch.testing.assert_close(reset_gru, fresh_gru)
            torch.testing.assert_close(reset_window, carried_window)
            self.assertEqual(reset_window.size(1), 2)
            self.assertFalse(torch.allclose(carried_gru, reset_gru))

            batch, _ = policy(collate([seen, remembered]), 2, reset_gru=True)
            torch.testing.assert_close(batch, torch.cat((reset_first, second)), atol=2e-6, rtol=1e-5)

    def test_value_features_replay_preserves_checkpoint_actor_logits(self):
        variant = "cnn-gnn-gru-tcn"
        torch.manual_seed(42)
        original = Policy(variant)
        with tempfile.TemporaryDirectory() as directory:
            checkpoint = Path(directory) / "actor.pt"
            save_checkpoint(original, checkpoint, variant)
            reloaded = load_checkpoint(checkpoint, variant)

        rows = [decision(2 + turn % 4, turn=turn) for turn in range(10)]
        frames = collate([rows[0], *rows])
        groups = [[list(range(1, len(rows) + 1))]]
        baseline = sequence_logits(original, frames, groups)
        enriched = sequence_logits(reloaded, frames, groups, with_value_features=True)
        for (indices, logits), (new_indices, new_logits, features) in zip(baseline, enriched, strict=True):
            torch.testing.assert_close(indices, new_indices)
            torch.testing.assert_close(logits, new_logits)
            self.assertEqual(features.shape, (indices.numel(), VALUE_FEATURES))
            self.assertTrue(features.isfinite().all().item())
            self.assertTrue(features.requires_grad)

    def test_actor_worker_rejects_training_only_critic_state(self):
        row = {**decision(3), "critic_state": [0] * 16}
        variant = "cnn-gnn-gru-tcn"
        with tempfile.TemporaryDirectory() as directory:
            checkpoint = Path(directory) / "actor.pt"
            save_checkpoint(Policy(variant), checkpoint, variant)
            args = SimpleNamespace(checkpoint=checkpoint, variant=variant, live=False, sample_seed=None)
            with patch("sys.stdin", io.StringIO(json.dumps(row) + "\n")):
                with self.assertRaisesRegex(ValueError, "training-only critic state"):
                    serve(args)

    def test_benchmark_worker_scopes_temporal_history_to_one_match_and_unit(self):
        variant = "cnn-gnn-gru-tcn"
        policy = Policy(variant)
        infer = policy.forward
        history = []

        def record(frame, steps, previous, **options):
            logits, next_state = infer(frame, steps, previous, **options)
            history.append((previous, next_state))
            return logits, next_state

        forced = decision(5, game=10, turn=2)
        forced["actions"] = forced["actions"][:1]
        forced["forced"] = True
        rows = [
            decision(3, game=10),
            decision(4, game=10, observer="P1-K2", turn=1),
            forced,
            decision(5, game=11),
            decision(6, game=11, observer="P1-K2", turn=1),
        ]
        replies = io.StringIO()
        args = SimpleNamespace(checkpoint=None, variant=variant, live=False, sample_seed=None)
        wire = "\n".join(map(json.dumps, rows))
        with (
            patch("runner.load_checkpoint", return_value=policy),
            patch.object(policy, "forward", side_effect=record),
            patch("sys.stdin", io.StringIO(wire)),
            patch("sys.stdout", replies),
        ):
            serve(args)

        self.assertEqual(len(history), len(rows))
        for index in (0, 1, 3, 4):
            self.assertIsNone(history[index][0])
        self.assertIs(history[2][0], history[0][1])
        selected = [json.loads(line)["selected"] for line in replies.getvalue().splitlines()]
        self.assertEqual(selected[2], 0)
        self.assertTrue(all(0 <= result < len(row["actions"]) for result, row in zip(selected, rows, strict=True)))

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
