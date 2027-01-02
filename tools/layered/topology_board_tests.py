"""Observable topology, teacher isolation and recurrent history checks."""
import unittest

import numpy as np
import torch

import board
from features import Relation, build_frame
from test_policy import decision
from board_worker import SelectiveHead
from topology_board import activity
from topology_board_transfer import heldout
from topology_board_worker import CHOICES, Policy, features, topology, train_selector


class TestTopology(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(852)
        self.model = board.runner.Policy(board.bench.VARIANT, head='hybrid').eval()
        self.model.scorer = SelectiveHead(self.model.scorer).eval()

    def test_pruning_protects_targets_and_objectives(self):
        f = build_frame(decision(1))
        for i, kind in enumerate(Relation):
            f.relations[0, i] = kind
        pruned = topology(f, 'pruned')
        for i, kind in enumerate(Relation):
            expected = 0 if kind in (Relation.NEARBY, Relation.REMEMBERED) else kind
            self.assertEqual(int(pruned.relations[0, i]), int(expected))
            self.assertEqual(int(f.relations[0, i]), int(kind))
        self.assertFalse(topology(f, 'local').relations.any())
        self.assertIs(topology(f, 'full'), f)

    def test_learned_routing_changes_with_visible_features(self):
        x = [features(build_frame(decision(2, turn=t))) for t in (0, 12)]
        data = train_selector(x * 20, [[0, 1, 0], [0, 0, 1]] * 20)
        p = Policy(self.model, 'learned', False, data | dict(choices=CHOICES))
        self.assertEqual(p.choose(build_frame(decision(2, turn=0))), 'pruned')
        self.assertEqual(p.choose(build_frame(decision(2, turn=12))), 'local')
        with self.assertRaises(ValueError):
            train_selector([], [])

    def test_private_fields_unknown_maps_and_incomplete_receipts(self):
        policy = Policy(self.model, 'pruned', False)
        for key in ('teacher', 'hidden_targets', 'target_cells', 'critic_state', 'truth'):
            with self.assertRaises(ValueError):
                policy.pick(decision(2) | {key: 0})
        self.assertFalse(policy.memory)
        r = decision(2)
        r['observation']['board']['mode'] = 'discovery'
        with self.assertRaises(ValueError):
            Policy(self.model, 'pruned', True).pick(r)
        with self.assertRaises(ValueError):
            activity(dict(decisions=2, local=1), 2, 'learned')

    def test_heldout_teacher_labels_cannot_affect_selector(self):
        modes = np.array(['control', 'control', 'classic', 'classic'])
        x = np.array([[1.], [-1.], [1.], [1.]])
        y = np.array([[1, 0, 0], [0, 0, 1], [0, 1, 0], [0, 1, 0]], dtype=bool)
        a = heldout('classic', modes, x, y)
        self.assertEqual(a['training_modes'], ['control'])
        self.assertEqual(a['training_contrasts'], 2)
        self.assertEqual(a['chosen']['full'], 2)
        self.assertEqual(a['teacher_matches']['learned'], 0)
        y[2:] = [1, 0, 0]
        b = heldout('classic', modes, x, y)
        self.assertEqual(a['chosen'], b['chosen'])
        self.assertEqual(b['teacher_matches']['learned'], 2)

    def test_forced_steps_advance_once_and_reset_between_games(self):
        policy = Policy(self.model, 'local', False)
        row = decision(1)
        row['actions'] = row['actions'][:1]
        self.assertEqual(policy.pick(row), 0)
        first = policy.memory['P1-K1']
        policy.pick(decision(2, observer='P1-K2'))
        self.assertIs(policy.memory['P1-K1'], first)
        policy.pick(decision(1, game=1))
        self.assertEqual(len(policy.memory), 1)
        self.assertEqual(policy.stats['control']['decisions'], 3)
        _, hist = policy.memory['P1-K1']
        self.assertEqual(hist.shape[1], 1)


if __name__ == '__main__':
    unittest.main()
