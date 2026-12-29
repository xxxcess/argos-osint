"""Regression checks for within-decision reuse across the BBK research exits."""
from types import SimpleNamespace
import unittest

import torch
from torch import nn

from fallback_labs import prepare, continue_plan
from runner import Policy, VARIANTS
from test_policy import collate, decision


class SharedExitTests(unittest.TestCase):
    @torch.no_grad()
    def test_board_replay_uses_incoming_state_and_one_encoding(self):
        frame = collate([decision(3)])
        for variant in VARIANTS:
            with self.subTest(variant=variant):
                policy = Policy(variant).eval()
                _, before = policy(frame, 1)
                expected = policy(frame, 1, before)
                calls = []
                hook = policy.spatial.register_forward_hook(lambda *args: calls.append(True))
                nodes = policy.encode_frame(frame)
                saved = nodes.clone()
                policy.score_encoded(frame, nodes, 1, before)
                actual = policy.score_encoded(frame, nodes, 1, before)
                hook.remove()
                torch.testing.assert_close(expected, actual, rtol=0, atol=0)
                torch.testing.assert_close(saved, nodes, rtol=0, atol=0)
                self.assertEqual(len(calls), 1)

    @torch.no_grad()
    def test_planner_preserves_masks_stop_and_terminal_steps(self):
        x = torch.zeros(1, 1, 12, 16)
        x[..., 11] = 1.
        x[..., -1, 15] = 1.
        candidates = [SimpleNamespace(action_id=i, features=x[0, 0, i]) for i in (0, 1, 10, -1)]
        legal = torch.zeros(1, 1, 12, dtype=torch.bool)
        legal[..., [0, 1, 10, -1]] = True
        evidence = torch.zeros(1, 1, 12, 16)
        logits = torch.zeros_like(legal, dtype=torch.float32)
        _, p, base = prepare(candidates, logits, x, legal)
        model = SimpleNamespace(future=nn.Linear(22, 1))
        before = base.clone()
        refined = continue_plan(model, x, legal, evidence, p, base)
        torch.testing.assert_close(base, before)
        self.assertEqual(refined[..., -1].item(), base[..., -1].item())
        self.assertTrue(torch.isneginf(refined[~legal]).all())
        self.assertGreater(refined[..., 0].item(), base[..., 0].item())
        x[..., 11] = .25
        torch.testing.assert_close(continue_plan(model, x, legal, evidence, p, base), base)
