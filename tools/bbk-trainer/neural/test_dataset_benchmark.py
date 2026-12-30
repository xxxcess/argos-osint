import random
import unittest
from pathlib import Path
from unittest.mock import patch

import torch

from dataset_benchmark import (
    CANDIDATE_NODES,
    HISTORY_STEPS,
    Inputs,
    LENSES,
    LensPolicy,
    NODE_INPUTS,
    PRODUCTS,
    SERIES_SIGNALS,
    SetLensPolicy,
    assess,
    choices_for,
    fit,
    layer_weights,
    named_donors,
    paired_comparisons,
    reference_choice,
    reference_logits,
    shuffled_sets,
    stack_set_inputs,
)
from features import Relation
from runner import Policy


def observed_sets():
    return [
        {
            "lens": lens,
            "eligible": lens != "change_investigation",
            "columns": [[0.5] * 12, [0.25] * 12, [0.75] * 12],
            "pairs": [[1.0, 0.3, 0.2, 0.1], [0.5, 0.25, 0.0, 0.125], [1.0, 0.0, 0.25, 0.25]]
            if lens == "entity_link_review" else [],
        }
        for lens in PRODUCTS
    ]


class DatasetBenchmarkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    @torch.inference_mode()
    def test_torch_and_scalar_logits_agree_after_permuting_fields_and_pairs(self):
        torch.manual_seed(137)
        model = SetLensPolicy()
        original = observed_sets()
        permuted = shuffled_sets(original, random.Random(18))
        inputs = stack_set_inputs([original, permuted])
        logits = model(inputs)
        artifact = {"abstain_logit": model.abstain_logit.item()}
        artifact.update({
            name: layer_weights(getattr(model, name)) for name in ("columns", "pairs", "hidden", "scorer")
        })
        reference = torch.tensor([reference_logits(artifact, entries) for entries in (original, permuted)])
        torch.testing.assert_close(logits, reference, atol=1e-6, rtol=0)
        torch.testing.assert_close(logits[0], logits[1], atol=1e-6, rtol=0)
        self.assertEqual(choices_for(logits, inputs.eligible), [reference_choice(row.tolist(), original) for row in logits])

    def test_eligibility_and_abstention_win_over_an_ineligible_or_tied_score(self):
        entries = observed_sets()
        self.assertEqual(reference_choice([0.4, 10.0, 0.2, 0.8], entries), "model_readiness")
        self.assertEqual(reference_choice([0.4, 10.0, 0.4, 0.4], entries), "abstain")
        self.assertEqual(reference_choice([0.4, 10.0, 0.8, 0.8], entries), "entity_link_review")

    def test_named_donors_preserve_paths_and_reject_reserved_or_repeated_names(self):
        self.assertEqual(named_donors(["classic-control=ci=fixtures/control.pt"]), {
            "classic-control": Path("ci=fixtures/control.pt"),
        })
        for specs in (["random_frozen=weights.pt"], ["same=a.pt", "same=b.pt"], ["No=weights.pt"], ["no="]):
            with self.assertRaises(ValueError):
                named_donors(specs)

    def test_frozen_donor_and_random_backbone_train_adapters_without_changing_backbone(self):
        torch.manual_seed(137)
        inputs = Inputs(
            torch.randn(2, CANDIDATE_NODES, NODE_INPUTS),
            torch.eye(CANDIDATE_NODES).expand(2, len(Relation) - 1, -1, -1),
            torch.randn(2, HISTORY_STEPS, SERIES_SIGNALS),
            torch.tensor([HISTORY_STEPS, HISTORY_STEPS - 1]),
        )
        labels = torch.eye(len(LENSES), dtype=torch.bool)[:2]
        donor = Policy("cnn-gnn-gru-tcn")
        torch.manual_seed(42)
        random_init = LensPolicy()
        with patch("dataset_benchmark.EPOCHS", 1):
            adapted_donor = fit(inputs, labels, 42, donor, frozen_backbone=True)
            adapted_random = fit(inputs, labels, 42, frozen_backbone=True)
        for model, source in ((adapted_donor, donor), (adapted_random, random_init)):
            for name in ("graph", "temporal"):
                backbone = getattr(model, name)
                self.assertTrue(all(not parameter.requires_grad for parameter in backbone.parameters()))
                initial = getattr(source, name).state_dict()
                for key, value in backbone.state_dict().items():
                    torch.testing.assert_close(value, initial[key], atol=0, rtol=0)
            self.assertTrue(model.scorer[0].weight.requires_grad)
            self.assertFalse(torch.equal(model.scorer[0].weight, random_init.scorer[0].weight))

    def test_paired_counts_compare_identical_fixtures_including_abstentions(self):
        linked, changes = "entity_link_review", "change_investigation"
        cases = [
            {"fixture_id": "one", "family": "links", "expected_lenses": [linked], "verified_lenses": [linked]},
            {"fixture_id": "two", "family": "links", "expected_lenses": [], "verified_lenses": []},
            {"fixture_id": "three", "family": "change", "expected_lenses": [changes], "verified_lenses": [changes]},
            {"fixture_id": "four", "family": "change", "expected_lenses": [changes], "verified_lenses": [changes]},
        ]
        assessed = assess(cases, {
            "left": [linked, "abstain", "abstain", changes],
            "right": ["abstain", linked, changes, changes],
        })
        comparison, = paired_comparisons(assessed["cases"], ["left", "right"])
        self.assertEqual(comparison["overall"]["useful_verified"], {
            "both": 1, "left_only": 1, "right_only": 1, "neither": 1, "left_minus_right": 0,
        })
        self.assertEqual(comparison["overall"]["matches_gold"]["left_minus_right"], 1)
        self.assertEqual(comparison["by_task"]["links"]["unsupported_recommendation"]["right_only"], 1)
        self.assertEqual(comparison["by_task"]["change"]["useful_verified"]["right_only"], 1)

    def test_multiscale_nodes_and_series_summary_invariants(self):
        from dataset_benchmark import (
            MULTISCALE_NODE_INPUTS,
            NODE_SIGNALS,
            SERIES_SUMMARY_INPUTS,
            multiscale_nodes,
            summarize_series,
        )
        raw = torch.zeros(2, 4, NODE_INPUTS)
        raw[0, 0, :NODE_SIGNALS] = 0.0
        raw[0, 1, :NODE_SIGNALS] = 0.033
        raw[0, 2, :NODE_SIGNALS] = 0.983
        raw[0, 3, :NODE_SIGNALS] = 1.0
        raw[1, :, :NODE_SIGNALS] = torch.tensor([-2.0, 5.0] * (NODE_SIGNALS // 2))
        raw[:, :, NODE_SIGNALS:] = 1.0
        expanded = multiscale_nodes(raw)
        self.assertEqual(expanded.shape, (2, 4, MULTISCALE_NODE_INPUTS))
        self.assertTrue(expanded.isfinite().all().item())
        # Small near-0 and near-1 deltas are amplified smoothly relative to linear scale.
        near_zero_delta = (expanded[0, 1, NODE_SIGNALS] - expanded[0, 0, NODE_SIGNALS]).item()
        near_one_delta = (expanded[0, 2, 2 * NODE_SIGNALS] - expanded[0, 3, 2 * NODE_SIGNALS]).item()
        self.assertGreater(near_zero_delta, 4.0 * 0.033)
        self.assertGreater(near_one_delta, 4.0 * 0.017)
        torch.testing.assert_close(expanded[:, :, -7:], raw[:, :, NODE_SIGNALS:])

        history = torch.arange(1, 2 * HISTORY_STEPS * SERIES_SIGNALS + 1, dtype=torch.float32).reshape(
            2, HISTORY_STEPS, SERIES_SIGNALS,
        )
        lengths = torch.tensor([0, 3], dtype=torch.long)
        summary, has_history = summarize_series(history, lengths)
        self.assertEqual(summary.shape, (2, SERIES_SUMMARY_INPUTS))
        self.assertEqual(has_history.squeeze(-1).tolist(), [0.0, 1.0])
        torch.testing.assert_close(summary[1, :SERIES_SIGNALS], history[1, 0])
        torch.testing.assert_close(summary[1, SERIES_SIGNALS:2 * SERIES_SIGNALS], history[1, 2])
        torch.testing.assert_close(summary[1, 2 * SERIES_SIGNALS:], history[1, :3].mean(dim=0))


if __name__ == "__main__":
    unittest.main()
