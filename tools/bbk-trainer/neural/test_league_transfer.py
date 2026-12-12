import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import torch

import dataset_sessions as sessions
from league_transfer import trial
from runner import Policy, save_checkpoint


class LeagueTransferTest(unittest.TestCase):
    def test_challenge_cannot_leak_a_training_seed(self):
        cases = {
            "train": [{"variant": "ordinary", "fixture_id": "ordinary-4"}],
            "held_out": [{"variant": "composition-shift", "fixture_id": "composition-shift-4"}],
        }
        with self.assertRaisesRegex(ValueError, "source seeds overlap"):
            sessions.session_splits(cases)
        with self.assertRaisesRegex(ValueError, "challenge templates"):
            sessions.session_splits({"train": cases["held_out"], "held_out": cases["train"]})

    def test_equal_encoders_produce_identical_decisions_for_matched_fits(self):
        torch.manual_seed(1)
        scope = sessions.Scope("scope", {}, torch.zeros(13, 19), torch.zeros(6, 13, 13),
                               (True, False, False), ("verified", "unsupported", "empty"))
        episodes = [(scope, scope._replace(identity="next"), scope)]
        inputs, labels = sessions.training_examples(episodes, sessions.DATA_SEED)
        with tempfile.TemporaryDirectory() as directory, patch.object(sessions, "EPOCHS", 1), \
                patch.object(sessions, "TIMED_STATES", 2), patch.object(sessions, "WARMUP_STATES", 1):
            donor = Path(directory) / "donor.pt"
            save_checkpoint(Policy(sessions.VARIANT), donor, sessions.VARIANT)
            report = trial({"control": donor, "league": donor}, inputs, labels, episodes, episodes, 42)
            for partition in ("held_out", "challenges"):
                result = report["control"][partition]
                self.assertEqual(result, report["league"][partition])
                self.assertEqual(result["budgeted_steps"], sessions.BUDGET)
                self.assertEqual(result["unsupported_executions"], 0)
