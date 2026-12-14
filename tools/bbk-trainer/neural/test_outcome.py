import io
import json
import math
import random
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import torch

from outcome_train import (
    CENTRAL_FEATURES,
    CLIP,
    ENTROPY_WEIGHT,
    VARIANT,
    ValueHead,
    center_returns,
    clipped_loss,
    load_rollouts,
    train_epoch,
    verify_behavior,
)
from runner import ROLLOUT_TEMPERATURE, Policy, batches, save_checkpoint, serve
from test_policy import decision


class HistoryProbe(torch.nn.Module):
    """Select index one only when this unit has committed history."""

    temporal = True

    def forward(self, frame, steps, state=None):
        logits = [[1, 0]] if state is None else [[0, 1]]
        return torch.tensor(logits), torch.tensor(1)


def live_decision(game, revision, unit="P1-K1"):
    return {**decision(3, game=game, observer=unit), "revision": revision}


def commit(game, revision):
    return {"event": "commit", "game": game, "revision": revision}


class OutcomeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def test_outcomes_center_by_mode_and_seat(self):
        outcomes = {
            0: (("classic", "P1"), "gnn_win"),
            1: (("classic", "P2"), "gnn_win"),
            2: (("control", "P1"), "draw"),
            3: (("control", "P2"), "truncated"),
            4: (("classic", "P1"), "planner_win"),
            5: (("classic", "P2"), "gnn_win"),
            6: (("control", "P1"), "gnn_win"),
            7: (("control", "P2"), "planner_win"),
        }
        advantages, summary = center_returns(outcomes)
        self.assertEqual(advantages, {0: 1, 1: 0, 2: -0.5, 3: 0.5, 4: -1, 5: 0, 6: 0.5, 7: -0.5})
        self.assertEqual(summary[2]["draw"], 1)
        self.assertEqual(summary[3]["mean_return"], -0.5)

    def test_policy_gradient_rewards_wins_and_penalizes_losses(self):
        logits = torch.zeros(2, 2, requires_grad=True)
        labels = torch.tensor([0, 0])
        old = torch.full((2,), -math.log(2))
        loss, _ = clipped_loss(logits, labels, old, torch.tensor([1.0, -1.0]))
        loss.backward()
        self.assertLess(logits.grad[0, 0].item(), 0)
        self.assertGreater(logits.grad[1, 0].item(), 0)

    def test_discovery_rollout_validates_against_its_selected_suite(self):
        rows = []
        for game in range(4):
            seat = ("P1", "P2")[game % 2]
            mode = ("classic", "discovery")[game // 2]
            event = decision(3, game=game, observer=f"{seat}-K1")
            event["observation"]["unit"]["team"] = seat
            event["observation"]["board"].update(mode=mode, control_zone=[])
            rows.append({**event, "selected": 0, "log_probability": -0.5})
            rows.append(dict(event="outcome", game=game, mode=mode, neural_seat=seat, result="draw"))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "rollout.jsonl"
            path.write_text("\n".join(map(json.dumps, rows)), encoding="utf-8")
            rollout = load_rollouts(path, pairs=2, mode_suite="classic-discovery")
            self.assertEqual({row["mode"] for row in rollout.outcomes}, {"classic", "discovery"})
            with self.assertRaisesRegex(ValueError, "rollout outcome does not match"):
                load_rollouts(path, pairs=2)

    def test_clipping_bounds_improvements_in_both_directions(self):
        gap = math.log(3) * ROLLOUT_TEMPERATURE
        logits = torch.tensor([[gap, 0], [-gap, 0]])
        labels = torch.tensor([0, 0])
        old = torch.full((2,), -math.log(2))
        loss, metrics = clipped_loss(logits, labels, old, torch.tensor([1.0, -1.0]))
        entropy = -(0.25 * math.log(0.25) + 0.75 * math.log(0.75))
        self.assertAlmostEqual(loss.item(), -CLIP - ENTROPY_WEIGHT * entropy, places=6)
        self.assertEqual(metrics["clip_fraction"], 1.0)

    def test_sampled_log_probabilities_replay_and_fine_tuning_moves_weights(self):
        games, observations = [], []
        for game in range(8):
            seat = ("P1", "P2")[game % 2]
            mode = ("classic", "control")[(game // 2) % 2]
            history = []
            for turn in range(11):
                row = decision(2 + turn % 3, game=game, observer=f"{seat}-K{1 + turn % 2}", turn=turn)
                row["observation"]["unit"]["team"] = seat
                row["observation"]["board"]["mode"] = mode
                if turn == 4:
                    row["actions"] = row["actions"][:1]
                    row["forced"] = True
                history.append(row)
            observations.extend(history)
            games.append((history, {
                "event": "outcome",
                "game": game,
                "mode": mode,
                "neural_seat": seat,
                "result": "gnn_win" if game < 4 else "planner_win",
            }))

        torch.manual_seed(42)
        policy = Policy(VARIANT)
        wire = "\n".join(json.dumps(row) for row in observations)
        with tempfile.TemporaryDirectory() as directory:
            checkpoint = Path(directory) / "start.pt"
            path = Path(directory) / "rollout.jsonl"
            save_checkpoint(policy, checkpoint, VARIANT)
            sampled = self.read_worker(checkpoint, wire, 17319)
            self.assertEqual(sampled, self.read_worker(checkpoint, wire, 17319))
            deterministic = self.read_worker(checkpoint, wire, None)
            self.assertTrue(all(set(reply) == {"selected"} for reply in deterministic))
            self.assertEqual(sampled[4], {"selected": 0, "log_probability": 0.0})
            replies = iter(sampled)
            with path.open("w", encoding="utf-8") as log:
                for history, outcome in games:
                    for row in history:
                        print(json.dumps({**row, **next(replies)}), file=log)
                    print(json.dumps(outcome), file=log)
            rollout = load_rollouts(path, pairs=4)
        groups = batches(rollout.sequences, random.Random(42))
        self.assertEqual((rollout.labels >= 0).sum().item(), 80)
        self.assertLess(verify_behavior(policy, rollout, groups), 1e-5)
        old = policy.scorer[0].weight.detach().clone()
        stats = train_epoch(policy, rollout, groups, torch.optim.AdamW(policy.parameters(), lr=0.0001))
        self.assertGreater(stats["optimizer_steps"], 0)
        self.assertFalse(torch.equal(old, policy.scorer[0].weight))
        with self.assertRaisesRegex(ValueError, "behavior log-probability replay mismatch"):
            rollout.behavior_logp -= 0.5
            verify_behavior(policy, rollout, groups)

    def test_centralized_value_uses_matched_decisions_and_exports_only_the_actor(self):
        torch.manual_seed(45)
        policy = Policy(VARIANT)
        games = []
        for game in range(8):
            seat = ("P1", "P2")[game % 2]
            mode = ("classic", "control")[(game // 2) % 2]
            history = [decision(3, game=game, observer=f"{seat}-K1", turn=turn) for turn in range(3)]
            for row in history:
                row["observation"]["unit"]["team"] = seat
                row["observation"]["board"]["mode"] = mode
            games.append((history, {
                "event": "outcome", "game": game, "mode": mode, "neural_seat": seat,
                "squad_size": 2 + game // 4, "result": "gnn_win" if game % 2 else "opponent_win",
            }))
        wire = "\n".join(json.dumps(row) for history, _ in games for row in history)
        with tempfile.TemporaryDirectory() as directory:
            checkpoint = Path(directory) / "actor.pt"
            path = Path(directory) / "rollout.jsonl"
            save_checkpoint(policy, checkpoint, VARIANT)
            replies = iter(self.read_worker(checkpoint, wire, 17319))
            with path.open("w", encoding="utf-8") as log:
                for history, outcome in games:
                    for row in history:
                        print(json.dumps({**row, **next(replies), "critic_state": [0.5] * CENTRAL_FEATURES}), file=log)
                    print(json.dumps(outcome), file=log)
            rollout = load_rollouts(path, 4, opponent=True, squads=True, centralized=True, budget=8)
            with self.assertRaisesRegex(ValueError, "critic state requires"):
                load_rollouts(path, 4, opponent=True)

            self.assertEqual(rollout.available_decisions, 24)
            self.assertEqual((rollout.labels >= 0).sum().item(), 8)
            self.assertTrue(all(len(history) == 3 for history in rollout.sequences.values()))
            groups = batches(rollout.sequences, random.Random(45))
            critic = ValueHead(centralized=True)
            optimizer = torch.optim.AdamW([*policy.parameters(), *critic.parameters()])
            self.assertLess(verify_behavior(policy, rollout, groups, critic), 1e-5)
            advantages = rollout.advantages.clone()
            before = critic.layers[0].weight.detach().clone()
            stats = train_epoch(policy, rollout, groups, optimizer, critic, fixed_budget=8)
            self.assertEqual(stats["optimizer_steps"], 1)
            self.assertGreater(stats["value_loss"], 0)
            self.assertFalse(torch.equal(before, critic.layers[0].weight))
            torch.testing.assert_close(rollout.advantages, advantages)

            save_checkpoint(policy, checkpoint, VARIANT)
            self.assertEqual(set(torch.load(checkpoint, weights_only=True)["state"]), set(policy.state_dict()))
            self.assertTrue(all(set(reply) == {"selected"} for reply in self.read_worker(checkpoint, wire, None)))

    def test_live_worker_isolates_games_and_advances_only_committed_history(self):
        messages = [
            live_decision(0, 8),
            live_decision(0, 9),
            commit(0, 8),
            live_decision(1, 0),
            commit(0, 9),
            live_decision(0, 10, "P1-K2"),
            commit(1, 0),
            live_decision(0, 10),
            commit(0, 10),
            {"event": "reset", "game": 0},
            live_decision(0, 11),
            live_decision(1, 1),
        ]
        replies = self.read_live_worker(messages)
        self.assertEqual(replies, [
            {"ready": True, "variant": VARIANT, "version": 1},
            {"selected": 0},
            {"selected": 0},
            {"committed": False},
            {"selected": 0},
            {"committed": True},
            {"selected": 0},
            {"committed": True},
            {"selected": 1},
            {"committed": True},
            {"reset": True},
            {"selected": 0},
            {"selected": 1},
        ])

    def test_live_worker_evicts_least_recently_used_game(self):
        messages = []
        for game in range(8):
            messages.extend((live_decision(game, 1), commit(game, 1)))
        messages.extend((live_decision(0, 2), live_decision(8, 1), live_decision(0, 2), live_decision(1, 2)))
        self.assertEqual(self.read_live_worker(messages)[-4:], [
            {"selected": 1}, {"selected": 0}, {"selected": 1}, {"selected": 0},
        ])

    def test_live_worker_rejects_more_unit_histories_than_rules_allow(self):
        messages = []
        for index in range(6):
            messages.extend((live_decision(0, index, f"unit-{index}"), commit(0, index)))
        messages.append(live_decision(0, 6, "extra-unit"))
        with self.assertRaisesRegex(ValueError, "exceeded its unit history budget"):
            self.read_live_worker(messages)

    def read_live_worker(self, messages):
        wire = "\n".join(json.dumps(row) for row in messages)
        with patch("runner.load_checkpoint", return_value=HistoryProbe()):
            return self.read_worker(None, wire, None, live=True)

    @staticmethod
    def read_worker(checkpoint, wire, seed, live=False):
        options = SimpleNamespace(checkpoint=checkpoint, variant=VARIANT, sample_seed=seed, live=live)
        output = io.StringIO()
        with patch("sys.stdin", io.StringIO(wire)), redirect_stdout(output):
            serve(options)
        return [json.loads(line) for line in output.getvalue().splitlines()]


if __name__ == "__main__":
    unittest.main()
