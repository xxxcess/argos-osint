"""Focused regression tests for the board credit and paired analysis."""
import json
import random
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

import torch
import board
from test_policy import decision


class BoardTests(unittest.TestCase):
    def test_credit_excludes_both_seats_from_fitted_fold(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'states.jsonl'
            rows = [dict(decision(i % 5, game=i), teacher=1) for i in range(12)]
            path.write_text(''.join(json.dumps(row) + '\n' for row in rows))
            frames, labels, sequences = board.runner.load_training(path)
            groups = board.runner.batches(sequences, random.Random(1))
            policy = board.runner.Policy(board.bench.VARIANT, head='hybrid')
            data = SimpleNamespace(frames=frames, labels=labels, sequences=sequences,
                                   returns=torch.zeros(13), advantages=torch.zeros(13))
            torch.manual_seed(11)
            prior, _ = board.local_credit(policy, data, groups)
            first = data.returns - data.advantages
            self.assertEqual(torch.count_nonzero(prior[:, 2:]).item(), 0)
            data.returns[1:3] = 1
            torch.manual_seed(11)
            board.local_credit(policy, data, groups)
            second = data.returns - data.advantages
            torch.testing.assert_close(first[1:7], second[1:7])
            self.assertFalse(torch.allclose(first[7:], second[7:]))

    def test_scarce_ap_increases_anchor_weight(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'rows.jsonl'
            rows = [decision(1), decision(1)]
            rows[1]['observation']['unit']['ap'] = 1
            path.write_text(''.join(json.dumps(row) + '\n' for row in rows))
            weights = board.ap_weight(path, [-1, 0, 1])
            self.assertEqual(weights[1, 0], weights[2, 0])
            self.assertLess(weights[1, 1], weights[2, 1])
            with self.assertRaises(ValueError):
                board.ap_weight(path, [-1, 0, 1, 0])

    def test_seat_swap_is_one_cluster(self):
        wins = {'mode': 'classic', 'result': 'gnn_win'}
        losses = {'mode': 'classic', 'result': 'planner_win'}
        result = board.paired_delta([wins, losses] * 3, [losses, wins] * 3, 'classic')
        self.assertEqual(result['paired_start_bootstrap95'], [0, 0])


if __name__ == '__main__':
    unittest.main()
