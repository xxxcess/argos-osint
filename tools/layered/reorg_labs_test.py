"""Safety and parity checks for the offline lab reorganization gate."""
import unittest

import numpy as np

import labs
import reorg_labs as gate
import topology_opening as opening


class Reorganization(unittest.TestCase):
    def setUp(self):
        self.visible = dict(arrivals=1, related=False, max_degree=1)

    def test_hysteresis(self):
        def decide(value, old=None, hold=False):
            return gate.choose("reorganize", "parallel", old, hold,
                               self.visible, lambda options: [value])[0]
        self.assertEqual(decide(.02), "parallel")
        self.assertEqual(decide(.021), "disconnected")
        self.assertEqual(decide(.05, "disconnected"), "parallel")
        self.assertEqual(decide(.051, "disconnected"), "disconnected")
        self.assertEqual(decide(1., "disconnected", True), "parallel")

    def test_eligibility(self):
        def fail(_):
            self.fail("ineligible state was scored")
        for e in [dict(self.visible, arrivals=0), dict(self.visible, max_degree=0)]:
            self.assertEqual(gate.choose("reorganize", "parallel", None, False, e, fail)[0],
                             "parallel")
        e = dict(self.visible, arrivals=0)
        result = gate.choose("unrestricted", "parallel", None, False, e, lambda options: [.001])
        self.assertEqual(result[0], "disconnected")
        self.assertFalse(gate.distinct("nearest", "parallel", e))

    def test_opening_survey(self):
        for s in labs.cases("train", 534, 1):
            public = s.new_episode().observe()
            for cs in (public, tuple(c for c in public if c.action_id == labs.STOP)):
                np.testing.assert_array_equal(gate.survey(*labs.frame(cs, None)[:3]),
                                              opening.survey(cs))

    def test_receipt_and_arrivals(self):
        x = np.zeros((labs.ACTIONS, labs.FEATURE_DIM))
        current = np.zeros(labs.ACTIONS, dtype=bool)
        current[[1, 2, labs.STOP]] = True
        prior = np.zeros(labs.WAIT, dtype=bool)
        prior[:2] = True
        adj = np.zeros((labs.ACTIONS, labs.ACTIONS), dtype=bool)
        adj[0, 1] = adj[1, 0] = True
        e = gate.evidence(x, current, np.zeros_like(adj), [1, 1], (prior, adj))
        self.assertEqual((e["arrivals"], e["last_hit"], e["related"]), (1, True, True))
        e = gate.evidence(x, current, np.zeros_like(adj), [0, 1], (current[:labs.WAIT], adj))
        self.assertEqual((e["arrivals"], e["last_hit"], e["related"]), (0, None, False))

    def test_refuse_new_panel_as_development(self):
        seed = labs.SEEDS[0]
        s = labs.cases("heldout", seed+2400, 1)[0]
        with self.assertRaisesRegex(ValueError, "development"):
            gate.fit_gate([dict(seed=seed, scenario=s.scenario_id)], {s.scenario_id: s})


if __name__ == "__main__":
    unittest.main()
