"""CPU-only tests for the local path, temporal cues and allocation receipts."""
import unittest

import torch

import board
from cognition_board_fit import CUES, learn, self_only, uncertainty
from cognition_board_report import replay
from cognition_board_worker import Player, predict
from test_policy import collate, decision


class CausalObserverTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(3834)
        self.model = board.runner.Policy(board.bench.VARIANT, head='hybrid').eval()
        self.fit = dict(cues=CUES, observer=dict(weights=[0.] * 6, bias=1., cutoff=.5))

    @torch.inference_mode()
    def test_cheap_path_matches_masked_messages(self):
        local = self_only(self.model)
        self.assertEqual(local.edge_types.numel(), 0)
        self.assertGreater(self.model.edge_types.numel(), 0)
        full_memory = cheap_memory = None
        for i in range(4):
            batch = collate([decision(i), decision(i + 1)])
            masked = batch._replace(relations=torch.zeros_like(batch.relations))
            logits, full_memory = self.model(masked, 1, full_memory)
            cheap, cheap_memory = local(batch, 1, cheap_memory)
            torch.testing.assert_close(logits, cheap, atol=1e-5, rtol=1e-5)
            for a, b in zip(full_memory, cheap_memory):
                torch.testing.assert_close(a, b, atol=1e-5, rtol=1e-5)

    def test_lagged_entropy_and_identity_isolation(self):
        player = Player(self.model, 'observer', False, self.fit)
        _, first = player.pick(decision(1))
        _, next_unit = player.pick(decision(2, observer='P1-K2'))
        _, second = player.pick(decision(2))
        _, reset = player.pick(decision(2, game=1))
        for e in (first, next_unit, reset):
            self.assertEqual(e[7][3:], (0., 0., 0.))
        self.assertEqual(second[7][-1], first[-1])
        self.assertEqual(len(player.slots), 1)
        self.assertAlmostEqual(uncertainty(torch.tensor([0., 0., 100.]), 2), 1., places=6)

    def test_forced_steps_update_history_once_and_do_not_use_full(self):
        player = Player(self.model, 'observer', False, self.fit)
        row = decision(1)
        row['actions'] = row['actions'][:1]
        selected, event = player.pick(row)
        self.assertEqual(selected, 0)
        self.assertFalse(event[4])
        self.assertEqual(player.slots['P1-K1'][0][1].shape[1], 1)
        _, next_event = player.pick(decision(2))
        self.assertTrue(next_event[4])
        self.assertGreater(next_event[7][3], 0.)
        self.assertEqual(next_event[7][-1], 0.)

    def test_alternate_advances_only_on_genuine_choices(self):
        player = Player(self.model, 'alternate', False, self.fit)
        free = decision(1)
        forced = decision(1) | {'forced': True}
        self.assertEqual([player.pick(r)[1][4] for r in (forced, free, forced, free, free)],
                         [False, True, False, False, True])

    def test_fit_uses_signed_benefit_and_excludes_missing_dimensions(self):
        gate = learn([[0., 1.], [1., 0.]] * 50, [-1., 1.] * 50)
        self.assertLess(predict(gate, [0., 1.]), gate['cutoff'])
        self.assertGreater(predict(gate, [1., 0.]), gate['cutoff'])
        with self.assertRaises(ValueError):
            predict(gate, [0.])

    def test_label_and_hidden_fields_cannot_enter(self):
        player = Player(self.model, 'observer', False, self.fit)
        for k in ('teacher', 'critic_state', 'target_cells', 'truth', 'hidden_targets'):
            with self.assertRaises(ValueError):
                player.pick(decision(1) | {k: 0})
        self.assertFalse(player.slots)

    def test_audit_rejects_future_entropy_and_overridden_graph(self):
        player = Player(self.model, 'observer', False, self.fit)
        records = []
        for i in range(2):
            _, event = player.pick(decision(i))
            event[7] = list(event[7])
            records.append(['control', *event, 100])
        stats, _ = replay(records, 'observer', 2, self.fit)
        self.assertEqual(stats['full'], 2)
        records[-1][5] = False
        with self.assertRaises(ValueError):
            replay(records, 'observer', 2, self.fit)
        records[-1][5] = True
        records[-1][8][-1] = .123
        with self.assertRaises(ValueError):
            replay(records, 'observer', 2, self.fit)


if __name__ == '__main__':
    unittest.main()
