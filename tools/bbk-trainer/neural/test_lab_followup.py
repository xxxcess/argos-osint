"""Research policy control contracts, not substitute model benchmark results."""
import unittest
from unittest.mock import patch
import torch

from labs_scenarios import WAIT, STOP
from lab_followup import (cases, choose, rank01, memory_input, HELDOUT_SEEDS,
                          AUX_TRAIN_SEED, CALIB_SEED, calibration_audit)


class StubAux:
    def predict(self, domain, candidates, history):
        p = {a.action_id: .4 for a in candidates if a.action_id not in (WAIT, STOP)}
        return {"plain_raw": p, "plain_calibrated": p,
                "graph_raw": p, "graph_calibrated": p,
                "stop_raw": .1, "stop_calibrated": .9}


class FollowupTests(unittest.TestCase):
    def test_seed_qualified_identities(self):
        families = [cases("kingdoms", "train", seed, 1)
                    for seed in (AUX_TRAIN_SEED, CALIB_SEED)]
        families.extend(cases("kingdoms", "heldout", seed, 1) for seed in HELDOUT_SEEDS)
        ids = [s.scenario_id for group in families for s in group]
        self.assertEqual(len(ids), len(set(ids)))

    def test_average_tied_ranks(self):
        self.assertEqual(rank01({0: 1., 1: 1., 2: 4.}), {0:.25, 1:.25, 2:1.})
        self.assertEqual(rank01({2: 9.}), {2:.5})

    def test_independent_stop_never_competes_with_probe_logits(self):
        c = cases("kingdoms", "heldout", HELDOUT_SEEDS[0], 1)[0].new_episode().observe()
        scores = {a.action_id: 100. if a.action_id == STOP else float(a.action_id) for a in c}
        with patch("lab_followup.moe_scores", return_value=(scores, None)):
            raw,_ = choose("semantic_independent_stop_raw","kingdoms",None,StubAux(),None,c,[],None)
            cal,_ = choose("semantic_independent_stop","kingdoms",None,StubAux(),None,c,[],None)
            forced,_ = choose("semantic_budget","kingdoms",None,StubAux(),None,c,[],None)
        self.assertEqual(raw, STOP)
        self.assertNotEqual(cal, STOP)
        self.assertEqual(cal, forced)

    def test_stop_requires_consensus_and_no_pending_arrival(self):
        aux = StubAux()
        for domain in ("kingdoms", "infil"):
            observations = [s.new_episode().observe() for s in
                            cases(domain, "heldout", HELDOUT_SEEDS[0], 4)]
            candidates = next(cs for cs in observations
                              if any(c.action_id not in (WAIT, STOP) for c in cs)
                              and any(c.action_id == WAIT for c in cs) == (domain == "infil"))
            def decide(opportunity, hit):
                pred = aux.predict(domain, candidates, [])
                pred["stop_calibrated"] = opportunity
                pred["plain_calibrated"] = dict.fromkeys(pred["plain_calibrated"], hit)
                with patch.object(aux, "predict", return_value=pred):
                    return choose("plain_probability_guarded", domain, None, aux, None,
                                  candidates, [], None)[0]
            self.assertEqual(decide(.05, .01) == STOP, domain == "kingdoms")
            self.assertNotEqual(decide(.30, .01), STOP)
            self.assertNotEqual(decide(.05, .10), STOP)

    def test_domain_memory_uses_same_tensors_without_mutation(self):
        state = (torch.ones(1, 1, 32), torch.ones(1, 6, 32))
        self.assertIsNone(memory_input(state,"kingdoms","domain"))
        self.assertIs(memory_input(state,"infil","full"), state)
        v,w = memory_input(state,"infil","domain")
        self.assertTrue(torch.allclose(v, state[0]*.8))
        self.assertEqual(w.shape[1],3)
        self.assertEqual(state[1].shape[1],6)

    def test_calibration_shared_audit_counts(self):
        s = cases("infil","heldout",HELDOUT_SEEDS[0],1)
        r = calibration_audit(s,StubAux())
        self.assertEqual(r["plain_raw"]["count"],r["graph_calibrated"]["count"])
        self.assertEqual(r["stop_raw"]["count"],r["stop_calibrated"]["count"])
        self.assertGreater(r["stop_raw"]["count"],0)


if __name__=="__main__":
    unittest.main()
