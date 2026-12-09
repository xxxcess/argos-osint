import random
import unittest

import torch

from dataset_benchmark import (
    PRODUCTS,
    SetLensPolicy,
    choices_for,
    layer_weights,
    reference_choice,
    reference_logits,
    shuffled_sets,
    stack_set_inputs,
)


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


if __name__ == "__main__":
    unittest.main()
