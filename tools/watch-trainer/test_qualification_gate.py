import unittest

import numpy as np

from qualification_gate import KINDS, WAIT, calibrate_gate, non_wait_scores, predict_gate
from scenarios import ACTIONS


class QualificationGateTests(unittest.TestCase):
    def test_gate_never_changes_non_wait_rank_or_singleton(self):
        mask = np.zeros((3, len(ACTIONS)), dtype=bool)
        mask[:, WAIT] = True
        mask[:2, [0, 1]] = True
        logits = np.zeros_like(mask, dtype=float)
        logits[:, 0] = 20
        logits[:, 1] = 19
        logits[:, WAIT] = 30
        thresholds = dict.fromkeys(KINDS, .5)
        predictions = predict_gate(logits, mask, np.array(['file']*3), thresholds,
                                   gate_scores=np.array([.9,.1,.99]))
        self.assertEqual(predictions.tolist(), [0, WAIT, WAIT])

    def test_calibration_accepts_ambiguity_and_rejects_ineligible_preferences(self):
        mask = np.ones((4, len(ACTIONS)), dtype=bool)
        mask[-1, :-1] = False
        logits = np.zeros_like(mask, dtype=float)
        logits[:, 1] = 4
        truth = np.zeros_like(mask)
        truth[0, 1] = True
        truth[1, WAIT] = True
        truth[2, :2] = True
        truth[3, WAIT] = True
        kinds = np.array(['request']*4)
        scores = np.array([.9,.1,.8,0.])
        panel = (logits,mask,truth,kinds,scores)
        receipt = calibrate_gate([panel])
        self.assertTrue(receipt['feasible'])
        self.assertEqual(receipt['calibration_controls'], [[1,1,3]])
        self.assertEqual(predict_gate(logits,mask,kinds,receipt['thresholds'],
                                      gate_scores=scores).tolist(), [1, WAIT, 1, WAIT])
        truth[3, 0] = True
        with self.assertRaises(ValueError):
            calibrate_gate([panel])

    def test_nonfinite_gate_rejected(self):
        m = np.ones((1,len(ACTIONS)),dtype=bool)
        with self.assertRaises(ValueError):
            predict_gate(np.zeros_like(m),m,np.array(['file']),dict.fromkeys(KINDS,.5),
                         gate_scores=np.array([np.nan]))


if __name__ == '__main__':
    unittest.main()
