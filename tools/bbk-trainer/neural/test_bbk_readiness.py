import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import bbk_readiness as readiness


def benchmark(pairs=200):
    modes = ("classic", "control")
    totals = {mode: {"mode": mode, "gnn_wins": 0, "planner_wins": 0,
                     "draws": 0, "truncated": 0} for mode in modes}
    timing = {mode: {"mode": mode, "decisions": [0, 0], "p95_decision_us": [80, 20]}
              for mode in modes}
    matches = []
    for pair in range(pairs):
        mode = modes[pair % 2]
        digest = hashlib.sha256(str(pair).encode()).hexdigest()
        for seat, result, count in (("P1", "gnn_win", "gnn_wins"), ("P2", "planner_win", "planner_wins")):
            if pair == 0:
                result, count = ("draw", "draws") if seat == "P1" else ("truncated", "truncated")
            turns = 300 if result == "truncated" else 5
            matches.append({"pair": pair, "start_sha256": digest, "mode": mode,
                            "starting_hour": (pair // 2 % 12) * 2, "gnn_seat": seat,
                            "result": result, "completed_turns": turns, "decisions": 2 * turns})
            if mode == "control":
                matches[-1]["control_scores"] = [0, 0]
            totals[mode][count] += 1
            timing[mode]["decisions"][0] += turns
            timing[mode]["decisions"][1] += turns
    return {
        "variant": "cnn-gnn-gru-tcn", "ruleset": 4, "planner_version": 1,
        "seed": 79013, "held_out_pairs": pairs, "matches": matches,
        "inference": {"decisions": 200, "p50_round_trip_us": 60, "p95_round_trip_us": 75},
        "by_mode": list(totals.values()),
        "evaluation": {"strict_choices": True, "max_unit_turns": 300,
                       "max_actions_per_unit_turn": 12, "modes": list(timing.values())},
    }


class ReadinessTest(unittest.TestCase):
    def test_timing_keeps_the_99_percent_boundary_and_policy_order(self):
        row = dict(mode="classic", decisions=[100, 100], decision_budget_us=750_000,
                   p50_decision_us=[400, 200], p95_decision_us=[750_000, 500], over_budget=[1, 2])
        result = readiness.decision_timing([row])["classic"]
        self.assertTrue(result["candidate"]["at_least_99_percent"])
        self.assertFalse(result["planner"]["at_least_99_percent"])
        self.assertIsNone(readiness.audit_report(benchmark())["completed_decision_timing"])
        for change in (dict(over_budget=[6, 0]), dict(over_budget=[True, 0]),
                       dict(p95_decision_us=[750_001, 500]), dict(p50_decision_us=[0]),
                       dict(decision_budget_us=800_000), dict(over_budget=[101, 0])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                readiness.decision_timing([dict(row, **change)])
        with self.assertRaises(ValueError):
            readiness.decision_timing([row, {"mode": "control"}])

    def test_reports_classic_outcomes_separately_and_keeps_gate_pending(self):
        audit = readiness.audit_report(benchmark())
        self.assertEqual(audit["classic_pairs"], 100)
        self.assertEqual(audit["classic_matches"], 200)
        self.assertEqual(audit["classic_outcomes"], {"wins": 99, "draws": 1, "losses": 99, "turn_limits": 1})
        self.assertEqual(audit["status"], "pending")
        self.assertEqual(audit["pending_evidence"], ["hidden_state_reads", "replay_divergences"])

    def test_classic_replay_must_account_for_both_seats_and_each_command(self):
        report = benchmark()
        games = [game for game in report["matches"] if game["mode"] == "classic"]
        for game in games:
            game["replay"] = dict(commands_replayed=game["decisions"],
                                  visibility_decisions=game["decisions"],
                                  events_compared=2 * game["decisions"], hidden_mutations=7,
                                  final_state_sha256="a" * 64)
        totals = report["classic_replay"] = dict(matches_checked=len(games), replay_divergences=0,
                                                  visibility_divergences=0)
        for field in ("commands_replayed", "visibility_decisions", "events_compared", "hidden_mutations"):
            totals[field] = sum(game["replay"][field] for game in games)
        audit = readiness.audit_report(report)
        self.assertEqual(audit["classic_replay"], totals)
        self.assertEqual(audit["pending_evidence"], ["hidden_state_reads"])
        self.assertEqual(audit["status"], "pending")
        for target, field, bad in (
            (games[1]["replay"], "final_state_sha256", "unknown"),
            (games[1]["replay"], "commands_replayed", 0),
            (games[0]["replay"], "visibility_decisions", False),
            (games[1]["replay"], "hidden_mutations", 0),
            (totals, "matches_checked", 199),
            (totals, "visibility_divergences", 1),
            (totals, "replay_divergences", False),
            (totals, "events_compared", 1),
            (games[-1], "replay", None),
        ):
            with self.subTest(field=field):
                old, target[field] = target[field], bad
                with self.assertRaisesRegex(ValueError, "Classic replay"):
                    readiness.audit_report(report)
                target[field] = old

    def test_rejects_total_pairs_that_include_too_few_classic_starts(self):
        with self.assertRaisesRegex(ValueError, "100 unique mirrored Classic starts"):
            readiness.audit_report(benchmark(pairs=100))

    def test_rejects_a_missing_match_or_a_nonmirrored_start(self):
        for field, bad in (("gnn_seat", "P1"), ("start_sha256", "f" * 64), ("starting_hour", 2)):
            with self.subTest(field=field):
                report = benchmark()
                report["matches"][1][field] = bad
                with self.assertRaisesRegex(ValueError, "share a start and swap seats"):
                    readiness.audit_report(report)
        report = benchmark()
        report["matches"].pop()
        with self.assertRaisesRegex(ValueError, "pair count disagrees"):
            readiness.audit_report(report)

    def test_rejects_duplicate_start_digests_even_with_distinct_pair_ids(self):
        report = benchmark()
        for game in report["matches"][4:6]:
            game["start_sha256"] = report["matches"][0]["start_sha256"]
        with self.assertRaisesRegex(ValueError, "100 unique mirrored Classic starts"):
            readiness.audit_report(report)

    def test_checks_strict_decision_budgets_and_reconciles_timings(self):
        report = benchmark()
        report["evaluation"]["strict_choices"] = False
        with self.assertRaisesRegex(ValueError, "missing strict, shared decision limits"):
            readiness.audit_report(report)
        report = benchmark()
        report["matches"][0]["decisions"] = (5 + 1) * (12 + 1) + 1
        with self.assertRaisesRegex(ValueError, "exceeded the reported decision limit"):
            readiness.audit_report(report)
        report = benchmark()
        report["evaluation"]["modes"][0]["decisions"][0] -= 1
        with self.assertRaisesRegex(ValueError, "timed decisions disagree"):
            readiness.audit_report(report)

    def test_reconciles_outcomes_and_turn_limits(self):
        report = benchmark()
        report["by_mode"][0]["draws"] += 1
        with self.assertRaisesRegex(ValueError, "outcome totals disagree"):
            readiness.audit_report(report)
        report = benchmark()
        report["matches"][1]["completed_turns"] -= 1
        with self.assertRaisesRegex(ValueError, "truncated before the turn limit"):
            readiness.audit_report(report)

    def test_cli_binds_report_bytes_and_rejects_the_wrong_seed(self):
        script = Path(readiness.__file__)
        data = json.dumps(benchmark()).encode()
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "matches.json"
            source.write_bytes(data)
            command = [sys.executable, str(script), str(source)]
            valid = subprocess.run(command, check=True, capture_output=True, text=True)
            invalid = subprocess.run([*command, "--seed", "42"], capture_output=True, text=True)
        self.assertEqual(json.loads(valid.stdout)["report_sha256"], hashlib.sha256(data).hexdigest())
        self.assertEqual(invalid.returncode, 2)
        self.assertIn("expected benchmark seed 42", invalid.stderr)


if __name__ == "__main__":
    unittest.main()
