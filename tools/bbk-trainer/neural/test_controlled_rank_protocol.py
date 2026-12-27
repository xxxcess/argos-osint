"""Pure protocol checks: no neural artifacts required."""
from dataclasses import replace
import unittest

from controlled_rank_protocol import cases, assert_disjoint, utility
from lab_calibration import fit_platt
from lab_decisions import shared_gate, null_aware_gate, cue
from labs_scenarios import Candidate, STOP, WAIT


def candidate(a, x=.5):
    f = [x]*8 + [.5, 0., 0., 1., 0., 0., float(a==WAIT), float(a==STOP)]
    return Candidate(a,tuple(f),0)


class ProtocolTests(unittest.TestCase):
    def test_shared_gate_independent_and_fixed(self):
        low = [candidate(0,.2),candidate(STOP)]
        pred={"plain_calibrated":{0:.09},"stop_calibrated":.29}
        self.assertEqual(shared_gate("kingdoms",low,[],pred=pred),STOP)
        self.assertIsNone(shared_gate("kingdoms",low,[],fixed_work=True))
        self.assertEqual(shared_gate("infil",[candidate(WAIT),*low],[],pred=pred),WAIT)
        self.assertEqual(shared_gate("infil",[candidate(WAIT),*low],[],fixed_work=True),WAIT)
        high=[candidate(0,.9), candidate(WAIT), candidate(STOP)]
        self.assertIsNone(shared_gate("infil",high,[],pred=pred))
        pred["plain_calibrated"][0]=.10
        self.assertIsNone(shared_gate("kingdoms",low,[],pred=pred))
        pred["plain_calibrated"][0]=.09
        pred["stop_calibrated"]=.30
        self.assertIsNone(shared_gate("kingdoms",low,[],pred=pred))
        self.assertEqual(shared_gate("infil",[candidate(WAIT),candidate(STOP)],[],fixed_work=True),WAIT)
        self.assertEqual(shared_gate("kingdoms",[candidate(STOP)],[],fixed_work=True),STOP)
        with self.assertRaises(ValueError):
            shared_gate("kingdoms", low, [], pred={"plain_calibrated":{},"stop_calibrated":.1})

    def test_null_aware_gate_contracts(self):
        low = [candidate(0,.2),candidate(STOP)]
        step0_null = {"plain_calibrated":{0:.30},"graph_calibrated":{0:.35},
                      "stop_calibrated":.40,"null_calibrated":.90}
        self.assertEqual(null_aware_gate("kingdoms",low,[],pred=step0_null),STOP)
        # Preserves shared WAIT rule when pending arrival exists.
        self.assertEqual(null_aware_gate("infil",[candidate(WAIT),*low],[],pred=step0_null),WAIT)
        # Active episode (hits >= 1) protects against shift-induced false stops.
        active_mid = {"plain_calibrated":{0:.09},"graph_calibrated":{0:.09},
                      "stop_calibrated":.25,"null_calibrated":.10}
        self.assertEqual(shared_gate("kingdoms",low,[(1,True)],pred=active_mid),STOP)
        self.assertIsNone(null_aware_gate("kingdoms",low,[(1,True)],pred=active_mid))
        active_exhausted = {"plain_calibrated":{0:.05},"graph_calibrated":{0:.06},
                            "stop_calibrated":.12,"null_calibrated":.10}
        self.assertEqual(null_aware_gate("kingdoms",low,[(1,True)],pred=active_exhausted),STOP)
        with self.assertRaises(ValueError):
            null_aware_gate("kingdoms",low,[],pred={"plain_calibrated":{},"graph_calibrated":{0:.1},"stop_calibrated":.1})

    def test_gate_matches_frozen_cue_controls(self):
        for s in cases("heldout",12345,2):
            ep=s.new_episode()
            while not ep.done:
                cs=ep.observe()
                for c in cs:
                    if c.action_id in (WAIT,STOP):
                        continue
                    for adaptive in (False,True):
                        self.assertEqual(cue(s.domain,c,adaptive=adaptive),ep._cue_score(c,adaptive))
                ep.step(ep.control_action("systematic"))

    def test_shift_is_deterministic_and_label_independent(self):
        base=cases("heldout",123,1)
        shifted=cases("heldout",123,1,shifted=True)
        self.assertEqual(shifted,cases("heldout",123,1,shifted=True))
        self.assertTrue(any(a._items!=b._items for a,b in zip(base,shifted)))
        for a,b in zip(base,shifted):
            self.assertEqual((a.scenario_id,a.budget,a.domain),(b.scenario_id,b.budget,b.domain))
            self.assertEqual([(i.action_id,i.target,i.group,i.kind) for i in a._items],
                             [(i.action_id,i.target,i.group,i.kind) for i in b._items])
            self.assertTrue(all(all(0.<=v<=1. for v in i.cues) for i in b._items))
            self.assertTrue(all(0<=j.arrival-i.arrival<=1 for i,j in zip(a._items,b._items)))
        with self.assertRaises(ValueError):
            assert_disjoint(base,shifted)
        with self.assertRaises(ValueError):
            cases("train",123,1,shifted=True)

    def test_content_overlap_rejected_even_when_ids_differ(self):
        train=cases("train",100,1)
        cal=cases("train",101,1)
        audit=cases("heldout",102,1)
        report=assert_disjoint(train,cal,audit)
        self.assertEqual([r["episodes"] for r in report],[12,12,12])
        with self.assertRaises(ValueError):
            assert_disjoint(train,[replace(train[0],scenario_id="different-id")])

    def test_fixed_gate_exhausts_budget_for_all_frozen_panels(self):
        for shifted in (False,True):
            for s in cases("heldout",12345,4,shifted=shifted):
                ep,history=s.new_episode(),[]
                while not ep.done:
                    cands=ep.observe()
                    gate=shared_gate(s.domain,cands,history,fixed_work=True)
                    if gate is None:
                        gate=min(c.action_id for c in cands if c.action_id not in (STOP,WAIT))
                    result=ep.step(gate)
                    history.append((gate,result.hit))
                self.assertEqual(ep.metrics()["work"],s.budget)

    def test_objective_and_platt(self):
        self.assertAlmostEqual(utility({"hits":2,"false_probes":3,"waits":1,"null_no_probe":False}),1.40)
        self.assertEqual(utility({"hits":0,"false_probes":0,"waits":0,"null_no_probe":True}),.45)
        a,b=fit_platt([(-2.,0),(-1.,0),(1.,1),(2.,1)])
        self.assertGreater(a,0.)
        self.assertTrue(-10.<b<10.)


if __name__ == "__main__":
    unittest.main()
