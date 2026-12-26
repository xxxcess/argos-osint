"""Research adapter contract checks; real checkpoint runs in hosted compare."""
import unittest
import torch

from features import MAX_ACTIONS, MAX_ENTITIES, Frame
from labs_scenarios import DOMAINS, STOP, generate_scenarios
from runner import COMBINED_VARIANT, Policy
from two_labs_benchmark import observation_frame, demonstrations, batch_rows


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


if __name__ == "__main__":
    unittest.main()
