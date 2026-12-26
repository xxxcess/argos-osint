"""Neural contract tests; hosted CPU PyTorch executes these."""
import unittest
from unittest.mock import patch

import torch

from controlled_rank_protocol import cases
from labs_scenarios import DOMAINS, STOP, WAIT, generate_scenarios
from two_labs_adapters import (
    CalibratedSetAdapter, CalibratedSetEnsemble, fit_calibrated_adapter, prepare_step
)
from two_labs_controlled import (
    SPECS, fit_rank, public_rank, rollout, training_trajectories, systematic_traces,
    fit_hit_calibrator,
)


class ControlledRankTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)

    def test_pooled_score_is_deployment_score(self):
        members=[CalibratedSetAdapter(use_backbone=False).eval() for _ in range(3)]
        ensemble=CalibratedSetEnsemble(members).eval()
        candidates=cases("train",992,1)[0].new_episode().observe()
        feats,legal,feedback=prepare_step(candidates,[],None)
        inp=(feats.unsqueeze(0),legal.unsqueeze(0),feedback.unsqueeze(0),1)
        with torch.inference_mode():
            individual=[m.raw_scores(*inp) for m in members]
            action,hit,state=ensemble.raw_scores(*inp)
            self.assertTrue(torch.allclose(action,torch.stack([a for a,_,_ in individual]).mean(0)))
            self.assertTrue(torch.allclose(hit,torch.stack([h for _,h,_ in individual]).mean(0)))
            combined,_,_=ensemble.forward_sequence(*inp)
            self.assertTrue(torch.allclose(combined,members[0].combine_logits(action,hit,inp[0],inp[1])))
        self.assertEqual(len(state),3)

    def test_all_calibration_cases_excluded_from_all_members(self):
        by_domain={d:generate_scenarios(d,"train",per_family=7,seed=889) for d in DOMAINS}
        model=CalibratedSetAdapter(use_backbone=False).eval()
        def fake_fit(fit, *a, **kw):
            return model,{}, {}, 1, 1
        def fake_cal(ensemble, pairs, *a, **kw):
            self.assertEqual(len(ensemble.members),3)
            self.assertTrue(all(m is ensemble for m,s in pairs))
            return {"calibration_episodes":len(pairs)}
        with patch("two_labs_adapters._fit_single_member",side_effect=fake_fit), \
             patch("two_labs_adapters._calibrate_ensemble",side_effect=fake_cal):
            _,report=fit_calibrated_adapter(by_domain,None,None,seed=42,use_backbone=False)
        reserve=set(report["calibration_scenario_ids"])
        self.assertEqual(len(reserve),48)
        self.assertEqual(report["calibration_mode"],"common-reserve-actual-ensemble")
        self.assertTrue(all(reserve.isdisjoint(ids) for ids in report["member_fit_scenario_ids"]))

    def test_matched_fit_and_no_special_rank_outputs(self):
        train=cases("train",120,1)
        traces=training_trajectories(train,None,None)
        m,stats=fit_rank(traces,SPECS["standalone"],102,epochs=1)
        reset,other=fit_rank(traces,(False,True,True),102,epochs=1)
        for key in ("optimizer_steps","seen_observations","seen_probe_labels","trainable_parameters"):
            self.assertEqual(stats[key],other[key])
        s=cases("heldout",121,1)[-1]
        candidates=s.new_episode().observe()
        scores,_=public_rank(m,SPECS["standalone"],candidates,[],None,None,None)
        self.assertEqual(set(scores),{c.action_id for c in candidates if c.action_id not in (STOP,WAIT)})
        row=rollout(s,"standalone","fixed_work",None,None,None,None,m,SPECS["standalone"])
        self.assertEqual(row["work"],s.budget)
        cal=systematic_traces(cases("train",122,1),None,None)
        params,report=fit_hit_calibrator(m,SPECS["standalone"],cal,None,None)
        for d in DOMAINS:
            self.assertGreater(params[d][0],0.)
            self.assertEqual(report[d]["raw"]["count"],report[d]["calibrated"]["count"])
        with self.assertRaises(ValueError):
            training_trajectories(cases("heldout",122,1),None,None)
        audit=systematic_traces(cases("heldout",122,1),None,None)
        with self.assertRaises(ValueError):
            fit_hit_calibrator(m,SPECS["standalone"],audit,None,None)


if __name__=="__main__":
    unittest.main()
