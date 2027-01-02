"""Causality, rollout, transfer and intervention boundaries."""
from dataclasses import replace
import unittest

import numpy as np
import torch

import cognition_labs as cog
import labs


class CognitiveRouter(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)
        torch.manual_seed(802)
        cls.model = labs.Investigator().eval()
        cls.train = labs.cases("train", 773, 1)
        cls.test = labs.cases("heldout", 774, 1)
        cls.router = np.zeros(12)

    def test_compact_and_temporal_ablations(self):
        full = (1., .75, .3, .1, .5, .8, .25, .125, .0, .0, .0, .0)
        compact = cog.observe(full, .75, cog.prediction_error(.875, False))
        self.assertEqual(compact, (1., .25, .875, .75, .3, .5, .875))
        self.assertEqual(cog.prediction_error(None, False), 0.)
        self.assertEqual(cog.observe(full, None, 0.)[-2:], (0., 0.))
        for arm, width in cog.WIDTH.items():
            self.assertEqual(cog.descriptor(arm, full, compact), compact[:width+1])

    def test_train_counterfactual_receipts(self):
        rows = list(cog.interventions(self.train[0], self.model, self.router))
        self.assertTrue(rows)
        for row in rows:
            i = row["step"]-1
            self.assertEqual(row["plan"][:i], row["direct"][:i])
            for name in ("plan", "direct"):
                ep = self.train[0].new_episode()
                for receipt in row[name]:
                    result = ep.step(receipt["action"])
                    self.assertEqual((result.hit, result.work), (receipt["hit"], receipt["work"]))
                self.assertTrue(ep.done)
                self.assertEqual(labs.utility(ep.metrics()), row[name+"_utility"])
            self.assertEqual(row["gain"], row["plan_utility"]-row["direct_utility"])

    def test_training_boundary(self):
        with self.assertRaisesRegex(ValueError, "training"):
            list(cog.interventions(self.test[0], self.model, self.router))
        with self.assertRaisesRegex(ValueError, "training"):
            cog.run(self.test[0], self.model, "selective", self.router, flip=0)

    def test_hidden_labels_and_pending_are_inaccessible(self):
        s = next(s for s in self.test if s.domain == "infil")
        altered = replace(s, _items=tuple(replace(i, target=not i.target,
                                                  cues=(0.,)*8 if i.arrival else i.cues)
                                          for i in s._items))
        a, b = [cog.run(case, self.model, "observer", np.ones(7), record=True)["steps"][0]
                for case in (s, altered)]
        for name in ("cues", "gain", "plan", "action", "prediction"):
            self.assertEqual(a[name], b[name])

    def test_real_skips_and_receipt_surprise(self):
        calls = []
        handle = self.model.future.register_forward_hook(lambda *args: calls.append(True))
        try:
            for s in self.test:
                calls.clear()
                row = cog.run(s, self.model, "observer", np.ones(7), record=True)
                self.assertEqual(sum(row["activation"]), len(calls))
                previous_error = 0.
                for t in row["steps"]:
                    self.assertEqual(t["cues"]["surprise"], previous_error)
                    previous_error = cog.prediction_error(t["prediction"], t["hit"])
                    self.assertEqual(t["eligible"], t["plan"])
                calls.clear()
                cog.run(s, self.model, "observer", np.zeros(7))
                self.assertFalse(calls)
        finally:
            handle.remove()

    def test_incumbent_equivalence_and_trace_parity(self):
        for s in self.test:
            row = cog.run(s, self.model, "selective", self.router)
            expected = labs.run(s, "selective", self.model, None, self.router)
            for key in ("activation", "receipts", "utility"):
                self.assertEqual(row[key], expected[key])
            trace = cog.trace(s, 774, "fresh", self.model, "selective", self.router, row)
            self.assertAlmostEqual(trace["steps"][-1]["utility"], expected["utility"])

    def test_transfer_only_replaces_gate(self):
        fits = [dict(domain=d, seed=5, model=d, router=self.router,
                     weights={"observer": [i]*7}) for i, d in enumerate(labs.DOMAINS)]
        for i, d in enumerate(labs.DOMAINS):
            model_hash, gates = cog.routers(fits, 5, d)
            self.assertEqual(model_hash, d)
            np.testing.assert_array_equal(gates["observer"], np.full(7, i))
            np.testing.assert_array_equal(gates["transfer"], np.full(7, 1-i))


if __name__ == "__main__":
    unittest.main()
