"""Pure-Python tests for the auxiliary research heads."""
from dataclasses import replace
import json
import math
import unittest

from lab_calibration import (
    BinaryModel,
    ResidualTree,
    calibration_summary,
    fit_auxiliary,
    fit_platt,
)
from labs_scenarios import Candidate, DOMAINS, STOP, WAIT, generate_scenarios


class AuxiliaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.train = tuple(s for d in DOMAINS for s in generate_scenarios(d,"train",1,700))
        cls.cal = tuple(s for d in DOMAINS for s in generate_scenarios(d,"train",1,800))
        cls.models, cls.report = fit_auxiliary(cls.train,cls.cal)

    def test_train_only_and_population_separation(self):
        held = generate_scenarios("kingdoms","heldout",1,900)
        with self.assertRaisesRegex(ValueError,"train-only"):
            fit_auxiliary(held,self.cal)
        with self.assertRaisesRegex(ValueError,"overlapping"):
            fit_auxiliary(self.train,self.train)
        with self.assertRaisesRegex(ValueError,"duplicate"):
            fit_auxiliary(self.train+self.train,self.cal)
        self.assertNotEqual(self.report["training_population_sha256"],
                            self.report["calibration_population_sha256"])

    def test_public_predictions_and_label_independence(self):
        for d in DOMAINS:
            s = generate_scenarios(d,"heldout",1,987)[0]
            # Switch *unobserved labels only*, leaving public cues unchanged.
            other = replace(s,_items=tuple(replace(i,target=not i.target) for i in s._items))
            a,b = s.new_episode().observe(),other.new_episode().observe()
            self.assertEqual(a,b)
            p = self.models.predict(d,a,[])
            self.assertEqual(p,self.models.predict(d,b,[]))
            ids={c.action_id for c in a if c.action_id not in (STOP,WAIT)}
            for name in ("plain_raw","graph_raw","plain_calibrated","graph_calibrated"):
                self.assertEqual(set(p[name]),ids)
                self.assertTrue(all(0<=v<=1 and math.isfinite(v) for v in p[name].values()))
            for name in ("stop_raw","stop_calibrated","null_raw","null_calibrated"):
                self.assertTrue(0<=p[name]<=1 and math.isfinite(p[name]))

    def test_plain_head_ignores_group_ids_and_group_receipts(self):
        for d in DOMAINS:
            s = generate_scenarios(d, "heldout", 1, 987)[0]
            obs = s.new_episode().observe()
            perturbed = []
            for c in obs:
                if c.action_id in (STOP, WAIT):
                    perturbed.append(c)
                else:
                    feats = list(c.features)
                    feats[9] = 1.0 - feats[9]
                    feats[10] = 1.0 - feats[10]
                    perturbed.append(replace(c, features=tuple(feats), group=(c.group + 1) % 4))
            base_pred = self.models.predict(d, obs, [])
            pert_pred = self.models.predict(d, tuple(perturbed), [])
            self.assertEqual(base_pred["plain_raw"], pert_pred["plain_raw"])
            self.assertEqual(base_pred["plain_calibrated"], pert_pred["plain_calibrated"])

    def test_graph_pair_and_serialization(self):
        for d in DOMAINS:
            h=self.report["heads"][d]
            self.assertEqual(h["plain"]["training_rows"],h["graph"]["training_rows"])
            self.assertEqual(h["plain"]["calibration_rows"],h["graph"]["calibration_rows"])
            self.assertEqual(h["plain"]["training_positive"],h["graph"]["training_positive"])
            self.assertGreater(h["graph"]["feature_count"],h["plain"]["feature_count"])
            self.assertGreater(h["stop"]["training_rows"],0)
            self.assertGreater(h["stop"]["training_positive"],0)
            self.assertGreater(h["stop"]["training_rows"]-h["stop"]["training_positive"],0)
            self.assertEqual(h["null"]["training_rows"],h["stop"]["training_rows"])
            self.assertGreater(h["null"]["training_positive"],0)
            self.assertGreater(h["null"]["training_rows"]-h["null"]["training_positive"],0)
            for name in ("plain", "graph", "stop", "null"):
                self.assertGreater(h[name]["l2"], 0.)
                self.assertGreaterEqual(h[name]["residual_trees"], 0)
        self.assertEqual(self.models.to_dict(),
                         json.loads(json.dumps(self.models.to_dict(),allow_nan=False)))

    def test_residual_tree_binary_model_contract(self):
        tree = ResidualTree(0, 0.0, 1, 0.0, -0.5, 0.25, 1, 0.0, 0.1, 0.75)
        model = BinaryModel((0.0, 0.0), (1.0, 1.0), (0.5, -0.5, 0.1), 1.2, -0.1, (tree,))
        self.assertAlmostEqual(model.logit((-1.0, -1.0)), 0.1 - 0.5 + 0.5 - 0.5)
        self.assertAlmostEqual(model.logit((1.0, 1.0)), 0.1 + 0.5 - 0.5 + 0.75)
        payload = model.to_dict()
        self.assertEqual(len(payload["trees"]), 1)
        self.assertEqual(payload, json.loads(json.dumps(payload, allow_nan=False)))
        with self.assertRaisesRegex(ValueError, "wrong auxiliary feature width"):
            model.logit((0.0,))

    def test_newton_platt_monotonicity_and_calibration(self):
        pairs = [(-2.5, 0), (-1.2, 0), (-0.4, 0), (0.3, 1), (1.4, 1), (2.2, 1)]
        a, b = fit_platt(pairs)
        self.assertGreater(a, 0.)
        self.assertTrue(math.isfinite(a) and math.isfinite(b))
        # Constant logits remain finite and strictly positive slope.
        a_const, b_const = fit_platt([(0.5, 0), (0.5, 1), (0.5, 0)])
        self.assertGreaterEqual(a_const, 0.001)
        self.assertTrue(math.isfinite(b_const))

    def test_deterministic_refit(self):
        other,report=fit_auxiliary(self.train,self.cal)
        self.assertEqual(self.models.to_dict(),other.to_dict())
        self.assertEqual(self.report,report)

    def test_calibration_metric(self):
        r=calibration_summary([(0.,0),(.2,0),(.8,1),(1.,1)])
        self.assertEqual(r["count"],4)
        self.assertEqual(r["positive"],2)
        self.assertAlmostEqual(r["brier"],.02)
        self.assertAlmostEqual(r["ece"],.1)
        self.assertAlmostEqual(r["prevalence"],.5)
        self.assertIsNone(calibration_summary([])["brier"])
        with self.assertRaises(ValueError):
            calibration_summary([(float("nan"),1)])


if __name__=="__main__":
    unittest.main()
