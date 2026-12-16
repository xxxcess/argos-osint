"""Evaluate VIG-2 on a sealed run without changing the frozen v2 grader."""

import argparse
import json
from pathlib import Path

import holdout_v2

WAIT_RESULT = "No additional local check selected. Resume on new evidence."
DECISIONLESS_KINDS = {"gap", "removed", "lookup"}


def summarize(manifest, report, cases, predictions):
    """Publish only aggregate measures and the identities of the graded artifacts."""
    violations = {key: len(ids) for key, ids in report["violations"].items()}
    correct_controls = 0
    wait_result_failures = 0
    for case_id, prediction in predictions.items():
        if prediction["selected"] != "wait":
            continue
        case = cases[case_id]
        # Native observation skips decisions for gaps, removals, and saved lookups.
        expected = (None, "") if case["focus"]["kind"] in DECISIONLESS_KINDS else (WAIT_RESULT,)
        if prediction["related"] != [] or "result" not in prediction or prediction["result"] not in expected:
            wait_result_failures += 1
        elif case["panel"] == "contract":
            correct_controls += 1
    violations["wait_result"] = wait_result_failures
    passed = (
        report["panel_gates_passed"] is True
        and report["primary"] == 3200
        and correct_controls == report["singleton_wait"] == 256
        and report["macro_preferred"] >= .95
        and report["missed"]["rate"] <= .05
        and report["unnecessary"]["rate"] <= .02
        and all(violations[key] == 0 for key in ("supported", "causal", "result_ok", "wait_result"))
    )
    return {
        "gate": "VIG-2",
        "passed": passed,
        "sealed_grader_passed": report["panel_gates_passed"],
        "primary": report["primary"],
        "singleton_wait": report["singleton_wait"],
        "singleton_wait_correct": correct_controls,
        "macro_preferred": report["macro_preferred"],
        "missed_rate": report["missed"]["rate"],
        "unnecessary_rate": report["unnecessary"]["rate"],
        "violations": violations,
        "digests": {key: manifest[key] for key in (
            "cases_sha256", "runtime_sha256", "checkpoint_sha256", "predictions_sha256",
            "label_policy_sha256", "evaluator_sha256", "capability_profiles_sha256",
        )},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    manifest, cases, predictions = holdout_v2.load_run(args.directory)
    result = summarize(manifest, holdout_v2.score(cases, predictions), cases, predictions)
    print(json.dumps(result, sort_keys=True, allow_nan=False))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
