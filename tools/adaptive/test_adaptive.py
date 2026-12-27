"""Offline regression checks for panel isolation, masks, budgets and export."""
import unittest

import torch
from torch import nn

from evaluate import evaluate, paired, replay
from panels import Check, Panel, past, retained_checks, table_checks, watch
from train import tensor_export, vectors


class AdaptiveTests(unittest.TestCase):
    def test_hidden_tail_affects_verification_only(self):
        sample = [["a", 10], ["b", 10]] * 8
        kinds = ["category", "integer"]
        null, = table_checks(kinds, sample * 2)
        shifted, = table_checks(kinds, sample + [["a", 10], ["b", 110]] * 8)
        self.assertEqual(null.inputs, shifted.inputs)
        self.assertFalse(null.useful)
        self.assertTrue(shifted.useful)

    def test_arrival_event_time_and_expiration(self):
        focus = watch.record("request", "job", 4_000_000, host="fixture.invalid", id=10)
        rejected = [dict(focus, id=11), dict(focus, id=9, at_ms=4_000_001),
                    dict(focus, id=8, at_ms=1)]
        self.assertEqual(past(rejected + [focus]), [])
        self.assertEqual(list(retained_checks(rejected + [focus])),
                         list(retained_checks([focus])))
        file = dict(focus, id=2, kind="file", subject="fixture")
        linked = list(retained_checks([file, focus]))
        self.assertEqual(sum(c.useful for c in linked), 1)
        independent = list(retained_checks([dict(file, host="other.invalid"), focus]))
        self.assertFalse(any(c.useful for c in independent))

    def test_gap_excludes_baseline(self):
        focus = watch.record("interface", "nic", 10_000, id=5, duration_ms=1000, sent=100)
        rows = [dict(focus, id=i, sent=10, at_ms=1000*i) for i in range(1, 4)]
        gap = watch.record("gap", "nic", 5000, id=4)
        self.assertTrue(any(c.useful for c in retained_checks(rows + [focus])))
        self.assertFalse(any(c.useful for c in retained_checks(rows + [gap, focus])))

    def test_budget_and_empty_panel(self):
        check = Check((1, 0, 1, 0, .75, 1, 0, 1), True)
        panel = Panel("a", "fixture", (check, check))
        scores = [[0.] * 7] * 2
        row = replay(panel, scores)
        self.assertEqual((row["work"], row["hits"], row["recall"]), (3, 1, .5))
        self.assertEqual(paired([row], [row])["ci95"], [0., 0.])
        stop = replay(panel, [[1.] * 2 + [0.] * 5] * 2)
        self.assertTrue(stop["false_stop"])
        self.assertEqual(stop["work"], 0)
        empty, = evaluate([Panel("b", "empty", ())], [])
        self.assertIsNone(empty["recall"])
        self.assertEqual(empty["recipe_slots"], 0)

    def test_export_orientation_and_relu(self):
        torch.manual_seed(17)
        model = nn.Sequential(nn.Linear(8, 16), nn.ReLU(), nn.Linear(16, 7))
        data = tensor_export("vigil", model)

        def affine(x, layer):
            return [b + sum(a * v for a, v in zip(row, x, strict=True))
                    for b, row in zip(data["b" + layer], data["w" + layer], strict=True)]

        for case in vectors(model, torch.rand(3, 8)):
            hidden = [max(0., v) for v in affine(case["inputs"], "1")]
            for expected, actual in zip(case["outputs"], affine(hidden, "2"), strict=True):
                self.assertAlmostEqual(expected, actual, places=5)

    def test_pinned_evaluation_snapshots(self):
        from regression import snapshots

        panels = list(snapshots())
        self.assertEqual(len(panels), 8)
        for panel, source in panels:
            self.assertTrue(source["license"])
            self.assertTrue(panel.checks, panel.family)
            for check in panel.checks:
                self.assertTrue(all(0 <= x <= 1 for x in check.inputs))

    def test_stop_checks_all_affordable_candidates_without_labels(self):
        from evaluate import calibrate_margin, should_defer
        positive = Check((1, 0, 0, 0, .5, 1, 0, 1), True)
        negative = Check(positive.inputs, False)
        low = [-3., 4., -1., 0., 0., 0., 0.]
        weak = [-4., -1., -1., 0., 0., 0., 0.]
        self.assertFalse(should_defer([low, weak], 0., [positive.inputs] * 2))
        self.assertTrue(should_defer([low], 2., [positive.inputs]))
        self.assertFalse(should_defer([low], 3., [positive.inputs]))
        panel = Panel("p", "fixture", (positive, negative))
        self.assertEqual(replay(panel, [low, weak], margin=0.)["hits"], 1)
        self.assertEqual(calibrate_margin([panel], [low, low]), 3.)
        self.assertEqual(calibrate_margin([Panel("n", "fixture", (negative,))], [low]), 0.)

    def test_wait_cannot_mask_false_stops(self):
        from evaluate import calibrate_margin
        panel = Panel("p", "fixture", (Check((1, 0, 0, 0, .5, 1, 0, 1), True),))
        scores = [[-10., -1., 10., 0., 0., 0., 0.]]
        self.assertTrue(replay(panel, scores, margin=1.)["false_wait"])
        margin = calibrate_margin([panel], scores)
        self.assertEqual(margin, -1.)
        self.assertEqual(replay(panel, scores, margin=margin)["hits"], 1)

    def test_observed_support_vetoes_even_high_confidence_stop(self):
        from evaluate import should_defer
        for contrast, history in ((0., .125), (.01, 0.)):
            observable = (1., 0., contrast, history, .5, 1., 0., 1.)
            self.assertFalse(should_defer([[-9., 12., -4.]], 0., [observable]))
        with self.assertRaises(ValueError):
            should_defer([[-9., 12., -4.]], 0., [])

    def test_independent_rank_preserves_other_heads(self):
        from ranking import Ranked, fit_rank
        x = torch.eye(8)
        base = nn.Sequential(nn.Linear(8, 16), nn.ReLU(), nn.Linear(16, 7))
        y = torch.arange(8).remainder(2).float()[:, None]
        rank, metrics = fit_rank(x, y, x, y)
        self.assertLessEqual(metrics["selected_brier"], metrics["raw_brier"])
        model = Ranked(base, rank)
        self.assertTrue(torch.equal(model(x)[:, 1:], base(x)[:, 1:]))
        data = tensor_export("vigil", model, 0., True)
        self.assertTrue(data["per_work"])
        self.assertEqual(data["rank"]["weights"], rank.weight[0].tolist())

    def test_cost_ranking_does_not_rescale_stop_threshold(self):
        expensive = Check((1, 0, 0, 0, 1., 1, 0, 1), False)
        cheap = Check((1, 0, 0, 0, .25, 1, 0, 1), True)
        panel = Panel("a", "fixture", (expensive, cheap))
        scores = [[1., -1., -1.] + [0.] * 4, [0., -1., -1.] + [0.] * 4]
        self.assertEqual(replay(panel, scores, margin=0.)["hits"], 0)
        self.assertEqual(replay(panel, scores, margin=0., per_work=True)["hits"], 1)
        low = [[-3., 2., -1.] + [0.] * 4] * 2
        self.assertTrue(replay(panel, low, margin=1., per_work=True)["stop"])

    def test_panel_tensors_and_deterministic_masked_fit(self):
        from train import fit, panel_tensors
        c1 = Check((1., 0., .8, .2, .25, 1., 0., 1.), True)
        c2 = Check((1., 0., .1, .0, .50, 0., 1., 1.), False)
        c3 = Check((1., 0., .0, .0, .25, 0., 0., 1.), False)
        panels = [Panel("p1", "f1", (c1, c2)), Panel("p2", "f2", (c3,)), Panel("empty", "f3", ())]
        px, py, pvalid, plogw, putil = panel_tensors(panels)
        self.assertEqual(tuple(px.shape), (2, 2, 8))
        self.assertEqual(tuple(py.shape), (2, 2, 7))
        self.assertTrue(bool(pvalid[0, 0]) and bool(pvalid[0, 1]) and bool(pvalid[1, 0]))
        self.assertFalse(bool(pvalid[1, 1]))
        self.assertAlmostEqual(float(putil[0, 0]), 1.0, places=5)
        self.assertAlmostEqual(float(putil[0, 1]), 0.0, places=5)
        self.assertAlmostEqual(float(plogw[0, 1]), 0.693147, places=4)
        m1 = fit(panels, seed=31, excluded=("relationship",))
        m2 = fit(panels, seed=31, excluded=("relationship",))
        for k in m1.state_dict():
            self.assertTrue(torch.equal(m1.state_dict()[k], m2.state_dict()[k]))
        self.assertTrue(torch.equal(m1[0].weight[:, 5], torch.zeros(16)))
