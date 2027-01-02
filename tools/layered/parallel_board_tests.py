"""Offline protocols and recurrent isolation for the two-view board worker."""
import unittest

import torch

import board
from features import Frame
from parallel_board import checked_activity
from parallel_board_worker import Policy, views
from test_policy import decision


class TestBoardPaths(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(17)
        self.model = board.runner.Policy(board.bench.VARIANT, head='hybrid').eval()

    def test_same_visible_input_and_only_local_relations_removed(self):
        packed = views(decision(2), True, False)
        for field in packed._fields:
            pair = getattr(packed, field)
            if field == 'relations':
                self.assertFalse(pair[0].any())
                self.assertTrue(pair[1].any())
            else:
                self.assertTrue(torch.equal(pair[0], pair[1]))

    @torch.inference_mode()
    def test_parallel_history_matches_two_independent_sequences(self):
        joint, separate = None, [None, None]
        for i in range(6):
            pair = views(decision(i, turn=i), True, False)
            logits, joint = self.model(pair, 1, joint)
            for branch in range(2):
                frame = Frame(*(v[branch:branch+1] for v in pair))
                scores, separate[branch] = self.model(frame, 1, separate[branch])
                torch.testing.assert_close(logits[branch], scores[0])
                gru, window = separate[branch]
                torch.testing.assert_close(joint[0][:, branch], gru[:, 0])
                torch.testing.assert_close(joint[1][branch], window[0])

    def test_forced_advance_unit_and_game_boundaries(self):
        policy = Policy(self.model, 'parallel', False)
        row = decision(1)
        row['actions'] = row['actions'][:1]
        self.assertEqual(policy.pick(row), 0)
        state = policy.memory['P1-K1']
        policy.pick(decision(1, observer='P1-K2'))
        self.assertIs(policy.memory['P1-K1'], state)
        policy.pick(decision(3, game=1))
        self.assertEqual(list(policy.memory), ['P1-K1'])
        fresh = Policy(self.model, 'parallel', False)
        fresh.pick(decision(3, game=1))
        for observed, expected in zip(policy.memory['P1-K1'], fresh.memory['P1-K1']):
            self.assertTrue(torch.equal(observed, expected))

    def test_private_input_and_unknown_search_cells_rejected(self):
        for key in ('teacher', 'truth', 'critic_state', 'hidden_targets', 'target_cells'):
            with self.assertRaises(ValueError):
                views(decision(2) | {key: []}, True, False)
        row = decision(1)
        row['observation']['board']['mode'] = 'discovery'
        with self.assertRaises(ValueError):
            views(row, True, True)
        with self.assertRaises(ValueError):
            checked_activity({'decisions': 1}, 2, 'parallel')


if __name__ == '__main__':
    unittest.main()
