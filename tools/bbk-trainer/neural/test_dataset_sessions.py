import unittest

import torch

from dataset_sessions import (
    ADVANCE, BUDGET, STOP, Scope, State, actor_input, eligible_actions, oracle,
    seen_findings, transition,
)


def scope(identity, first="verified"):
    return Scope(identity, {}, torch.zeros(13, 19), torch.zeros(6, 13, 13),
                 (True, False, False), (first, "unsupported", "empty"))


class DatasetSessionTest(unittest.TestCase):
    def test_future_receipts_cannot_change_visible_state(self):
        head = scope("head", "empty")
        tail = scope("tail")
        sessions = ((head, tail), (head, tail._replace(receipts=("empty", "unsupported", "empty"))))
        state = State()
        inputs = [actor_input(session[0], state, eligible_actions(session, 0)) for session in sessions]
        self.assertTrue(all(torch.equal(left, right) for left, right in zip(*inputs)))
        self.assertEqual(oracle(sessions[0])(state)[2], (ADVANCE,))
        self.assertEqual(oracle(sessions[1])(state)[2], (STOP,))
        seen = transition(sessions[0], state, 1)
        observed = actor_input(head, seen, eligible_actions(sessions[0], 0))
        self.assertEqual(observed.checked[1].tolist(), [1, 0])
        advanced = transition(sessions[0], seen, ADVANCE)
        self.assertEqual(advanced.events[-1].outcome, "advance")
        verified = transition(sessions[0], advanced, 1)
        self.assertEqual(seen_findings(verified.events), {("tail", 1)})

    def test_revisit_deduplicates_by_scope_and_lens(self):
        shared = scope("same")
        session = (shared, scope("different"), shared)
        self.assertEqual(oracle(session)(State())[0], 2)
        state = State()
        for action in (1, ADVANCE, 1, ADVANCE):
            state = transition(session, state, action)
        observed = actor_input(shared, state, eligible_actions(session, state.scope))
        self.assertEqual(observed.checked[1].tolist(), [1, 1])
        with self.assertRaisesRegex(ValueError, "ineligible"):
            transition(session, state, 2)
        state = transition(session, state, 1)
        self.assertEqual(state.events[-1].outcome, "duplicate")
        self.assertEqual(seen_findings(state.events), {("same", 1), ("different", 1)})
        state = transition(session, state, STOP)
        self.assertEqual(len(state.events), BUDGET)
        with self.assertRaisesRegex(ValueError, "ended"):
            transition(session, state, 1)

    def test_session_policy_preserves_frozen_backbone_across_all_heads(self):
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        import dataset_sessions as sessions_mod
        from decision_head import HEADS
        from runner import Policy, save_checkpoint

        shared = scope("same")
        episodes = [(shared, scope("different"), shared)]
        inputs, labels = sessions_mod.training_examples(episodes, sessions_mod.DATA_SEED)
        donor = Policy(sessions_mod.VARIANT)
        with tempfile.TemporaryDirectory() as directory, patch.object(sessions_mod, "EPOCHS", 2):
            checkpoint = Path(directory) / "donor.pt"
            save_checkpoint(donor, checkpoint, sessions_mod.VARIANT)
            for kind in HEADS:
                with self.subTest(head=kind):
                    first = sessions_mod.fit(kind, checkpoint, inputs, labels, seed=42)
                    second = sessions_mod.fit(kind, checkpoint, inputs, labels, seed=42)
                    for name in ("graph", "temporal"):
                        backbone = getattr(first, name)
                        self.assertTrue(all(not p.requires_grad for p in backbone.parameters()))
                        expected = getattr(donor, name).state_dict()
                        for key, value in backbone.state_dict().items():
                            torch.testing.assert_close(value, expected[key], atol=0, rtol=0)
                    with torch.inference_mode():
                        torch.testing.assert_close(first(inputs)[0], second(inputs)[0], atol=0, rtol=0)


if __name__ == "__main__":
    unittest.main()
