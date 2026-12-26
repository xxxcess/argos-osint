"""Research adapter contract checks; real checkpoint runs in hosted compare."""
import unittest
import torch

from features import MAX_ACTIONS, MAX_ENTITIES, Frame
from labs_scenarios import DOMAINS, STOP, generate_scenarios
from runner import COMBINED_VARIANT, Policy
from two_labs_benchmark import observation_frame, demonstrations, batch_rows
from two_labs_adapters import (
    CalibratedSetAdapter,
    CalibratedSetEnsemble,
    fit_calibrated_adapter,
    pick_adapter_action,
    prepare_step,
    split_train_calibration,
    split_train_folds,
)


class AdapterTests(unittest.TestCase):
    def test_frame_layout_and_candidate_mask(self):
        for domain in DOMAINS:
            scenario = generate_scenarios(domain, "train", per_family=1, seed=456)[0]
            episode = scenario.new_episode()
            public = episode.observe()
            generic = observation_frame(public, [], False)
            semantic = observation_frame(public, [], True)
            for frame in (generic, semantic):
                self.assertEqual(tuple(frame.board.shape), (12, 14, 14))
                self.assertEqual(int(frame.legal.sum()), len(public))
                self.assertEqual(frame.legal.numel(), MAX_ACTIONS)
            for i, c in enumerate(public):
                self.assertTrue(torch.allclose(semantic.nodes[MAX_ENTITIES+i, 18:34],
                                               torch.tensor(c.features)))
            self.assertFalse(torch.equal(generic.nodes, semantic.nodes))

    def test_actual_architecture_can_score_both_adapters(self):
        # Random weights only for ABI unit test; not the experiment.
        torch.set_num_threads(1)
        model = Policy(COMBINED_VARIANT, head="hybrid").eval()
        public = generate_scenarios(DOMAINS[0], "train", per_family=1, seed=52)[0].new_episode().observe()
        for semantic in (False, True):
            frame = observation_frame(public, [], semantic)
            with torch.inference_mode():
                score, state = model(Frame(*(x.unsqueeze(0) for x in frame)), 1)
                self.assertEqual(tuple(score.shape), (1, MAX_ACTIONS))
                self.assertEqual(len(state), 2)
                self.assertTrue(torch.isfinite(score[0, frame.legal]).all())

    def test_paired_training_labels_and_masks(self):
        cases = generate_scenarios(DOMAINS[0], "train", per_family=1, seed=96)
        demos = demonstrations(cases)
        self.assertTrue(demos)
        _, steps, first, legal = batch_rows(demos, 0)
        for mode in (1, 2):
            _, other_steps, other, mask = batch_rows(demos, mode)
            self.assertEqual(steps, other_steps)
            self.assertTrue(torch.equal(first, other))
            self.assertTrue(torch.equal(legal, mask))
        keep = first >= 0
        self.assertTrue(legal[keep, first[keep]].all())

    def test_calibrated_set_adapter_preserves_frozen_backbone_and_splits(self):
        torch.set_num_threads(1)
        backbone = Policy(COMBINED_VARIANT, head="hybrid").eval().requires_grad_(False)
        before = {k: v.clone() for k, v in backbone.state_dict().items()}
        train_by_domain = {
            d: generate_scenarios(d, "train", per_family=3, seed=77) for d in DOMAINS
        }
        fit_s, cal_s = split_train_calibration(train_by_domain, cal_per_family=1)
        self.assertTrue({s.scenario_id for s in fit_s}.isdisjoint({s.scenario_id for s in cal_s}))
        folds = split_train_folds(train_by_domain, n_folds=3)
        self.assertEqual(len(folds), 3)
        seen_oof = set()
        for f_fit, f_oof in folds:
            fit_ids = {s.scenario_id for s in f_fit}
            oof_ids = {s.scenario_id for s in f_oof}
            self.assertTrue(fit_ids.isdisjoint(oof_ids))
            self.assertTrue(seen_oof.isdisjoint(oof_ids))
            seen_oof.update(oof_ids)
        adapter, info = fit_calibrated_adapter(
            train_by_domain, observation_frame, backbone, seed=11,
            use_backbone=True, epochs_stage1=1, epochs_dagger=1, cal_per_family=1,
            fusion_grid=(0.5,), stop_grid=(-1.0, 0.0), wait_grid=(0.0,),
        )
        self.assertIsInstance(adapter, CalibratedSetEnsemble)
        self.assertIsInstance(adapter.members[0], CalibratedSetAdapter)
        self.assertGreater(info["trainable_parameters"], 0)
        for key, value in before.items():
            self.assertTrue(torch.equal(value, backbone.state_dict()[key]))
        ep = train_by_domain[DOMAINS[0]][0].new_episode()
        cands = ep.observe()
        feats, legal, fb = prepare_step(cands, [], observation_frame, backbone)
        self.assertEqual(int(legal.sum()), len(cands))
        self.assertTrue(torch.isfinite(feats).all())
        self.assertTrue(torch.isfinite(fb).all())
        action, state = pick_adapter_action(adapter, cands, [], None, observation_frame, backbone)
        self.assertIn(action, [c.action_id for c in cands])
        self.assertIsNotNone(state)


if __name__ == "__main__":
    unittest.main()
