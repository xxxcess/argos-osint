"""Checks for the gate, causal state and transition audit."""
import unittest

import numpy as np
import torch

import board
from board_worker import SelectiveHead
from features import build_frame
from reorg_board_fit import inputs
from reorg_board_report import replay
from reorg_board_worker import CHOICES, DWELL, MARGIN, Player, transition
from test_policy import decision
from topology_board_worker import Policy, features


class ReorgTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(173)
        self.model = board.runner.Policy(board.bench.VARIANT, head='hybrid').eval()
        self.model.scorer = SelectiveHead(self.model.scorer).eval()
        width = len(features(build_frame(decision(2))))
        self.fit = dict(choices=CHOICES,
                        opening=dict(coef=np.zeros((width, 3)), bias=[0, 1, 0], choices=CHOICES),
                        switch=dict(coef=np.zeros((2 * width, 3)), bias=[0, 0, 1]))

    def test_change_uses_only_previous_and_current(self):
        now, prev = np.array([1, 3]), np.array([3, 1])
        np.testing.assert_array_equal(inputs(now, prev), [1, 3, 2, 2])

    def test_strict_margin_and_dwell(self):
        self.assertEqual(transition('sticky', 2, DWELL, True, 0, MARGIN), 2)
        self.assertEqual(transition('sticky', 2, DWELL, True, 0, MARGIN + .001), 0)
        self.assertEqual(transition('sticky', 2, DWELL - 1, True, 0, 1), 2)
        self.assertEqual(transition('sticky', 2, DWELL, False, 0, 1), 2)
        self.assertEqual(transition('opening', 2, 10, True, 0, 1), 2)

    def test_forced_advances_history_without_switch_and_units_are_independent(self):
        policy = Player(self.model, 'sticky', False, self.fit)
        for _ in range(DWELL):
            self.assertEqual(policy.pick(decision(1))[1][5], 1)
        row = decision(1)
        row['actions'] = row['actions'][:1]
        self.assertEqual(policy.pick(row)[1][5], 1)
        self.assertEqual(policy.slots['P1-K1'][1], DWELL + 1)
        self.assertEqual(policy.pick(decision(2, observer='P1-K2'))[1][5], 1)
        self.assertEqual(policy.pick(decision(1))[1][5], 2)
        self.assertEqual(policy.slots['P1-K1'][1], 1)
        self.assertEqual(policy.pick(decision(1, game=1))[1][5], 1)
        self.assertEqual(len(policy.slots), 1)

    def test_repeated_matches_frozen_policy(self):
        original = Policy(self.model, 'learned', False, self.fit['opening'])
        repeated = Player(self.model, 'repeated', False, self.fit)
        for turn in range(8):
            row = decision(2, turn=turn)
            self.assertEqual(original.pick(row), repeated.pick(row)[0])
            for a, b in zip(original.memory['P1-K1'], repeated.slots['P1-K1'][3]):
                torch.testing.assert_close(a, b, atol=0, rtol=0)

    def test_no_private_inputs(self):
        policy = Player(self.model, 'sticky', False, self.fit)
        for k in ('teacher', 'critic_state', 'target_cells', 'truth', 'hidden_targets'):
            with self.assertRaises(ValueError):
                policy.pick(decision(1) | {k: 0})
        self.assertFalse(policy.slots)

    def test_replay_detects_prohibited_switch(self):
        record = ['classic', 3, 'A', 1, 1, 0, 1, 2, 1500]
        switch = ['classic', 3, 'A', 1, 0, .12, 0, 1, 1500]
        with self.assertRaises(ValueError):
            replay([record, switch], 'sticky', 2)
        stats, example = replay([record] * DWELL + [switch], 'sticky', DWELL + 1)
        self.assertEqual(stats['switches'], 1)
        self.assertEqual(example[-1]['before'], 'pruned')


if __name__ == '__main__':
    unittest.main()
