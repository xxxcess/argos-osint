"""Pure-Python tests for the auxiliary research heads."""
from dataclasses import replace
import json
import math
import unittest

from lab_calibration import calibration_summary, fit_auxiliary
from labs_scenarios import DOMAINS, STOP, WAIT, generate_scenarios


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
        self.assertEqual(self.models.to_dict(),
                         json.loads(json.dumps(self.models.to_dict(),allow_nan=False)))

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
