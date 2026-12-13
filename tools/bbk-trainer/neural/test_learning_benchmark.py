import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import learning_benchmark as pilot


class LeagueScheduleTest(unittest.TestCase):
    def test_rematches_share_budget_and_start_but_change_frozen_opponents(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            args = SimpleNamespace(trainer="trainer", output=output, rollout_pairs=24,
                                   decisions_per_round=384, epochs_per_round=4)
            checkpoints = {"imitation": output / "imitation.pt"}
            for name, *_ in pilot.STAGES:
                checkpoints[name] = output / f"{name}.pt"
                checkpoints[name].write_text(name, encoding="utf-8")

            for name, critic, start, opponents in pilot.STAGES:
                if name not in ("planner-rematch", "league-rematch"):
                    continue
                expected = ("self-play", "centralized") if name == "league-rematch" else (None, None)
                rounds = [
                    {"seed": 17323 + index, "training_decisions": 384,
                     "opponent_checkpoint_sha256": pilot.digest(checkpoints[opponent]) if opponent else None}
                    for index, opponent in enumerate(expected)
                ]
                report = {
                    "starting_checkpoint_sha256": pilot.digest(checkpoints["self-play"]),
                    "actor_checkpoint_sha256": pilot.digest(checkpoints[name]),
                    "optimizer_steps": 8,
                    "parameter_delta_l2": 1.0,
                    "critic_parameter_delta_l2": 1.0,
                    "rounds": rounds,
                }
                with patch.object(pilot, "run_report", return_value=report) as run:
                    pilot.train(args, name, critic, checkpoints, start, opponents)
                    command = run.call_args.args[0]
                    self.assertEqual(command[command.index("--checkpoint") + 1], str(checkpoints["self-play"]))
                    self.assertEqual([command[i + 1] for i, flag in enumerate(command) if flag == "--opponent-checkpoint"],
                                     [str(checkpoints[opponent]) for opponent in expected if opponent])
                    for key, bad in (("seed", 17319), ("training_decisions", 383),
                                     ("opponent_checkpoint_sha256", "unknown")):
                        with patch.dict(rounds[0], {key: bad}), self.assertRaisesRegex(ValueError, "unexpected budget"):
                            pilot.train(args, name, critic, checkpoints, start, opponents)
