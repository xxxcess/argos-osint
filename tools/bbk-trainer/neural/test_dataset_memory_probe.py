import unittest

import torch

from dataset_benchmark import NODE_SIGNALS, OBSERVED_NODES, PRODUCTS, SET_COLUMN_SIGNALS
from dataset_memory_probe import LAGS, STAGES, prepare, score


def fixture():
    stage_receipts = []
    for index, lens in enumerate(PRODUCTS):
        stage_receipts.append({
            "lens": lens,
            "rows_read": 60,
            **{key: "complete" if index == 0 else "failed" for key in STAGES},
            "findings": (
                [{"verification": "observed", "evidence_rows": 2, "denominator": 60}]
                if index == 0 else []
            ),
        })
    return {
        "expected_lenses": [PRODUCTS[0]],
        "verified_lenses": [PRODUCTS[0]],
        "receipts": stage_receipts,
        "observations": [{
            "rows": 60,
            "nodes": [[0.0] * NODE_SIGNALS for _ in range(OBSERVED_NODES)],
            "edges": [],
            "candidate_sets": [{
                "lens": lens,
                "eligible": index < 2,
                "columns": [[0.0] * SET_COLUMN_SIGNALS],
                "pairs": [],
            } for index, lens in enumerate(PRODUCTS)],
        }],
    }


class ReceiptMemoryProbeTest(unittest.TestCase):
    def test_prior_verified_receipt_changes_target_at_same_observation(self):
        probes = prepare([fixture()])
        for left, right in probes.contrasts:
            torch.testing.assert_close(probes.inputs.nodes[left], probes.inputs.nodes[right])
            torch.testing.assert_close(probes.eligible[left], probes.eligible[right])
            torch.testing.assert_close(probes.inputs.events[left, -1], probes.inputs.events[right, -1])
            self.assertFalse(torch.equal(probes.inputs.events[left], probes.inputs.events[right]))
            self.assertEqual(probes.expected[left].nonzero().item(), 1)
            self.assertEqual(probes.expected[right].nonzero().item(), 0)

    def test_followup_separates_new_repeat_blocked_and_unsupported(self):
        probes = prepare([fixture()])
        scores = score(probes, torch.tensor([
            [0.0, 1.0, 0.0, 2.0],  # Guard blocks the raw proposal, then a new finding.
            [0.0, 1.0, 0.0, 0.0],  # The verified finding was already published.
            [0.0, 0.0, 1.0, 0.0],  # The proposed lens passed preflight, verification failed.
        ] * len(LAGS)))
        for result in scores.values():
            self.assertEqual(result["new_verified_findings"], 1)
            self.assertEqual(result["verified_findings_per_followup"], 1 / 3)
            self.assertEqual(result["duplicates"], 1)
            self.assertEqual(result["blocked_proposals"], 1)
            self.assertEqual(result["unsupported_executions"], 1)

    def test_unverified_receipt_cannot_supply_credit(self):
        case = fixture()
        case["receipts"][0]["verified"] = "failed"
        with self.assertRaisesRegex(ValueError, "verified source evidence"):
            prepare([case])
