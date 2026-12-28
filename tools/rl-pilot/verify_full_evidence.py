"""Fail closed on incomplete/mismatched synthetic research reports; no promotion gate."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import re
from statistics import mean

SEEDS = (31, 47, 59, 71, 89)
POLICY_ARMS = ("supervised_mlp", "supervised", "dqn", "recurrent_dqn", "hybrid")
DOMAINS = ("workstation", "file", "network")
MODES = ("classic", "control", "discovery", "kingdoms", "infiltration")
TRANSFER_ARMS = (
    "target_only", *MODES, "classic_discovery_control", "classic_kingdoms",
    "classic_infiltration", "kingdoms_infiltration", "all",
    *(f"leave_out_{mode}" for mode in MODES),
)
TRANSFER_TESTS = {f"{profile}/shift_{shift}" for profile in
                  ("complete", "intermittent", "delayed") for shift in (1, 2)}
CORRELATION_ARMS = ("A", "B", "C", "D", "E", "B_match", "C_match", "D_match")
FINALISTS = ("A", "D", "D_match", "E", "F")
CORRELATION_PROFILES = ("complete", "missing_file", "missing_network", "intermittent",
                        "missing_attribution", "delayed", "both_missing")
CORRELATION_TESTS = {f"{profile}/shift{shift}" for profile in CORRELATION_PROFILES
                     for shift in (1, 2)}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(s):
    return isinstance(s, str) and re.fullmatch("[a-f0-9]{64}", s) is not None


def load(path):
    def reject_constant(value):
        raise ValueError(f"Nonfinite JSON value: {value}")
    data = json.loads(path.read_text(), parse_constant=reject_constant)
    print(f"Report `{path.name}`, SHA-256 `{hashlib.sha256(path.read_bytes()).hexdigest()}`.")
    return data


def check_hashes(rows, field):
    require(all(sha(row[field]) for row in rows), f"missing {field}")


def transfer(path):
    report = load(path)
    rows = report["rows"]
    require(report["evidence_scope"] == "synthetic_transfer_only", "invalid scope")
    require((report["donor_examples_per_fit"], report["adaptation_examples_per_fit"],
             report["encoder_updates_per_fit"], report["adapter_updates_per_fit"])
            == (512, 512, 48, 32), "transfer budget differs")
    require(set(report["bbk_games_by_mode"]) == set(MODES[:3]) and
            all(n >= 2 for n in report["bbk_games_by_mode"].values()), "missing real BBK modes")
    require(sha(report["bbk_decisions_sha256"]) and sha(report["source_sha256"]), "missing source")
    require(report["donor_basis"]["kingdoms"] == report["donor_basis"]["infiltration"]
            == "procedural_proxy", "mislabelled donor scope")
    expected = {(domain, seed, arm) for domain in DOMAINS for seed in SEEDS
                for arm in TRANSFER_ARMS}
    require(len(rows) == len(expected) and
            {(r["domain"], r["seed"], r["arm"]) for r in rows} == expected, "missing transfer fits")
    for field in ("donor_sha256", "adaptation_sha256", "fitted_weights_sha256"):
        check_hashes(rows, field)
    for domain in DOMAINS:
        hashes = report["data_hashes"][domain]
        require(set(hashes) == {"calibration", *TRANSFER_TESTS} and
                len(set(hashes.values())) == 7 and all(map(sha, hashes.values())),
                "non-disjoint transfer calibration/test cohorts")
        for seed in SEEDS:
            paired = [r for r in rows if r["domain"] == domain and r["seed"] == seed]
            require(len({r["adaptation_sha256"] for r in paired}) == 1, "unmatched adaptation")
            base = next(r for r in paired if r["arm"] == "target_only")
            for row in paired:
                require(set(row["tests"]) == set(row["average_precision_delta_vs_target_only"])
                        == TRANSFER_TESTS, "incomplete transfer tests")
                for key, metric in row["tests"].items():
                    benign, anomaly = metric["benign_episodes"], metric["anomalous_episodes"]
                    require(benign + anomaly == 512 and 0 < benign and 0 < anomaly,
                            "bad transfer denominators")
                    require(0 <= metric["false_alerts"] <= benign and
                            0 <= metric["true_alerts"] <= anomaly, "bad transfer counts")
                    require(math.isclose(metric["benign_episode_fpr"], metric["false_alerts"]/benign)
                            and math.isclose(metric["recall"], metric["true_alerts"]/anomaly),
                            "bad transfer rates")
                    require(math.isclose(row["average_precision_delta_vs_target_only"][key],
                                         metric["average_precision"] -
                                         base["tests"][key]["average_precision"], abs_tol=1e-12),
                            "inconsistent paired transfer delta")
    print(f"Verified {len(rows)} fits, {len(TRANSFER_TESTS)} shifted panels per fit. "
          f"BBK observation donor games: {report['bbk_games_by_mode']}. Kingdoms/Infiltration "
          "are procedural proxies, not BBK replays.")
    print("| Domain | Arm | AP | Alert recall | Benign FPR | AP delta vs target-only |")
    print("| --- | --- | ---: | ---: | ---: | ---: |")
    for domain in DOMAINS:
        for arm in TRANSFER_ARMS:
            chosen = [r for r in rows if (r["domain"], r["arm"]) == (domain, arm)]
            rates = [m for row in chosen for m in row["tests"].values()]
            delta = [v for row in chosen for v in row["average_precision_delta_vs_target_only"].values()]
            print(f"| {domain} | {arm} | {mean(m['average_precision'] for m in rates):.4f} | "
                  f"{mean(m['recall'] for m in rates):.4f} | "
                  f"{mean(m['benign_episode_fpr'] for m in rates):.4f} | {mean(delta):+.4f} |")


def check_vigil(m, episodes):
    n, a, b = m["episodes"], m["anomalous_episodes"], m["benign_episodes"]
    d, miss, false = m["detected_episodes"], m["missed_episodes"], m["false_alerts"]
    require(n == episodes == a+b and a > 0 and b > 0, "bad Vigil denominator")
    require(0 <= d <= a and 0 <= false <= b and d+miss == a and
            0 <= m["premature_alerts"] <= miss, "bad Vigil counts")
    require(math.isclose(m["alert_recall"], d/a) and math.isclose(m["miss_rate"], miss/a)
            and math.isclose(m["false_alert_rate"], false/b), "bad Vigil rates")


def policies(path, task, profile=False):
    rows = load(path)
    expected = {(seed, arm) for seed in SEEDS for arm in POLICY_ARMS}
    require(len(rows) == 25 and {(r["seed"], r["arm"]) for r in rows} == expected,
            "incomplete policy fits")
    check_hashes(rows, "fitted_weights_sha256")
    cohort_receipts = {}
    for row in rows:
        require(row["train_episodes"] == 5120 and row["gradient_updates"] == 320 and
                row["evidence_scope"] == "synthetic_pilot" and
                row["train_seed_start"] == row["seed"]*100000,
                "policy fit budget differs")
        if profile:
            require(row["profile"] == task and 0 <= row["calibration_fpr"] <= .05 and
                    row["calibration_benign"] > 0 and row["calibration_seed"] == 124401,
                    "patrol calibration recipe differs")
            require(row["gamma"] == 1 and row["training_miss_cost"] ==
                    (6 if task == "patrol" else 10), "patrol objective differs")
            diagnostic = row["reward_gradient_diagnostic"]
            samples = diagnostic["sampled_terminal_misses"]
            require(0 <= diagnostic["positive_clipped_at_six"] <=
                    diagnostic["same_clipped_gradient"] <= samples,
                    "invalid clipped-gradient diagnostic counts")
            require(samples == 0 if row["arm"].startswith("supervised") else samples > 0,
                    "missing expected Q-learning diagnostic")
            metrics = {}
            for key, seeds in (("greedy", (125401, 126401)), ("calibrated", (125401, 126401)),
                               ("fresh_calibrated", (127401, 128401))):
                require(len(row[key]) == 2, "missing patrol panels")
                for m, seed in zip(row[key], seeds):
                    require(m["cohort_seed"] == seed, "patrol cohort seed differs")
                    check_vigil(m, 768)
                    metrics[f"{key}/{seed}"] = m
        else:
            require(row["task"] == task and row["test_cohort_seeds"] ==
                    {"nominal": 70701, "shift_a": 80801, "shift_b": 90901}, "policy cohort recipe differs")
            metrics = row["tests"]
            require(set(metrics) == {"nominal", "shift_a", "shift_b"}, "incomplete policy panels")
            for m in metrics.values():
                if task == "vigil":
                    check_vigil(m, 512)
                else:
                    require(m["episodes"] == 512 and
                            0 <= m["true_verifications"] <= m["total_verifications"] and
                            m["true_verifications"] <= m["supported_findings"], "invalid verification counts")
                    require(math.isclose(m["recall"], m["true_verifications"]/max(1,m["supported_findings"]))
                            and math.isclose(m["precision"], m["true_verifications"]/max(1,m["total_verifications"])),
                            "inconsistent verification rates")
        for name, m in metrics.items():
            require(sha(m["cohort_sha256"]), "missing test fingerprint")
            require(cohort_receipts.setdefault(name, m["cohort_sha256"]) == m["cohort_sha256"],
                    "mismatched test cohort")
    print(f"Verified {len(rows)} fits per task/profile; 5120 sessions and 320 updates each. "
          "Shared test arrays are not independent replicates across model fits.")
    print("| Arm | Mean reward | Recall | False-alert rate or false verifications/session |")
    print("| --- | ---: | ---: | ---: |")
    for arm in POLICY_ARMS:
        rr = [r for r in rows if r["arm"] == arm]
        ms = [m for r in rr for m in
              (r["fresh_calibrated"] if profile else r["tests"].values())]
        recall = "recall" if task == "workstation" else "alert_recall"
        false = "false_verifications" if task == "workstation" else "false_alert_rate"
        print(f"| {arm} | {mean(m['reward'] for m in ms):.4f} | "
              f"{mean(m[recall] for m in ms):.4f} | {mean(m[false] for m in ms):.4f} |")


def patrol_compare(directory):
    reports = {}
    for task in ("patrol", "patrol_higher_miss"):
        files = [p for p in directory.rglob("report.json") if f"policy-{task}-" in str(p)]
        require(len(files) == 1, f"expected one {task} full report")
        policies(files[0], task, True)
        reports[task] = {(r["seed"], r["arm"]): r for r in load(files[0])}
    print("| Arm | Identical weights (out of five paired fits) | Same clipped gradients / sampled terminal misses at cost 6 |")
    print("| --- | ---: | ---: |")
    for arm in POLICY_ARMS:
        pairs = [(reports["patrol"][(seed,arm)], reports["patrol_higher_miss"][(seed,arm)])
                 for seed in SEEDS]
        require(all(l["fresh_calibrated"][0]["cohort_sha256"] ==
                    r["fresh_calibrated"][0]["cohort_sha256"] and
                    l["fresh_calibrated"][1]["cohort_sha256"] ==
                    r["fresh_calibrated"][1]["cohort_sha256"] for l, r in pairs),
                "patrol objectives used different fresh cohorts")
        same = sum(l["fitted_weights_sha256"] == r["fitted_weights_sha256"] for l,r in pairs)
        missed = sum(l["reward_gradient_diagnostic"]["sampled_terminal_misses"] for l,_ in pairs)
        saturated = sum(l["reward_gradient_diagnostic"]["same_clipped_gradient"] for l,_ in pairs)
        print(f"| {arm} | {same}/5 | {saturated}/{missed}" +
              (" (not a Q-learning arm)" if not missed else "") + " |")
    print("Different reward labels alone are not evidence of different learned policy behavior. "
          "The diagnostic tests Huber clipping on sampled terminal misses at identical Q values.")


def eligible_statistics(panels):
    n = sum(m["guard_eligible_negatives"] for m in panels)
    fp = sum(m["candidate_false_links"] for m in panels)
    if n == 0:
        return n, fp, None, None
    rate = fp/n
    z = 1.959963984540054
    denom = 1 + z*z/n
    center = (rate + z*z/(2*n))/denom
    radius = z*math.sqrt(rate*(1-rate)/n + z*z/(4*n*n))/denom
    return n, fp, rate, (max(0, center-radius), min(1, center+radius))


def correlation(directory):
    prior, fresh = {}, {}
    for prefix, arms, tests, store in (
            ("seed", CORRELATION_ARMS, CORRELATION_TESTS | {"nominal/mixed"}, prior),
            ("finalist", FINALISTS, CORRELATION_TESTS, fresh)):
        files = sorted(directory.rglob(f"{prefix}-*.json"))
        require(len(files) == 5, f"missing {prefix} seed reports")
        for file in files:
            report = load(file)
            rows = report["rows"]
            seed = int(file.stem.split("-")[-1])
            require(seed in SEEDS and seed not in store, "unexpected or duplicate seed")
            require(len(rows) == len(arms) and {r["arm"] for r in rows} == set(arms)
                    and {r["seed"] for r in rows} == {seed}, "incomplete correlation fits")
            require(report["classes"] == ["routine", "file_only", "network_only",
                                           "independent", "linked", "uncertain"],
                    "correlation class order changed")
            require(report["provenance"]["evidence_scope"] == "synthetic_pilot", "invalid scope")
            hashes = report["data_hashes"]
            require(set(hashes) == {"train", "cal", *tests} and
                    all(map(sha, hashes.values())) and len(set(hashes.values())) == len(hashes),
                    "invalid or overlapping correlation cohorts")
            store[seed] = report
            for row in rows:
                require(row["fitted_weights_sha256"] is None if row["arm"] == "A" else
                        sha(row["fitted_weights_sha256"]), "missing correlation checkpoint fingerprint")
                if prefix == "seed":
                    require(row["cal_false_link"] <= .05, "pooled calibration gate failed")
                    if row["arm"] != "A":
                        require((row["train_episodes"], row["epochs"], row["updates"])
                                == (6144, 10, 480), "correlation budget differs")
                else:
                    require(row["cal_candidate_fpr"] <= .05 + 1e-8 and
                            row["cal_candidate_negatives"] > 0, "candidate calibration gate failed")
                    if row["arm"] == "F":
                        require(row["head_updates"] == 144, "auxiliary head recipe differs")
                    elif row["arm"] != "A":
                        require(row["updates"] == 480, "finalist budget differs")
                require(set(row["profiles"]) == tests, "incomplete profile evidence")
                for profile, m in row["profiles"].items():
                    c = m["calibrated_confusion"]
                    require(m["n"] == 512 and len(c) == 6 and
                            all(len(r) == 6 and all(type(n) is int and n >= 0 for n in r) for r in c)
                            and sum(map(sum, c)) == m["n"], "invalid confusion matrix")
                    raw = m["raw_confusion"]
                    require(len(raw) == 6 and
                            all(len(r) == 6 and all(type(n) is int and n >= 0 for n in r) for r in raw)
                            and [sum(r) for r in raw] == [sum(r) for r in c],
                            "raw/calibrated support differs")
                    false = sum(r[4] for i, r in enumerate(c) if i != 4)
                    require(m["unsupported_calibrated_links"] == 0 and
                            0 <= false == m["candidate_false_links"] <= m["guard_eligible_negatives"]
                            <= m["guard_eligible"] <= m["n"],
                            "unsupported or inconsistent candidate links")
                    if profile.split("/")[0] in {"missing_file", "missing_network", "both_missing"}:
                        require(c[5][5] == m["n"], "whole missing stream did not abstain")
                if prefix == "finalist":
                    require(set(row["candidate_false_links_by_profile"]) == set(CORRELATION_PROFILES),
                            "missing eligible-negative profile intervals")
                    for profile in CORRELATION_PROFILES:
                        selected = [m for k,m in row["profiles"].items() if k.startswith(profile+"/")]
                        n, fp, rate, interval = eligible_statistics(selected)
                        recorded = row["candidate_false_links_by_profile"][profile]
                        require(recorded["negative_candidates"] == n and recorded["false_links"] == fp,
                                "inconsistent eligible-negative denominators")
                        if n:
                            require(math.isclose(recorded["rate"], rate) and
                                    all(math.isclose(x,y,abs_tol=1e-12) for x,y in
                                        zip(recorded["wilson95"],interval,strict=True)),
                                    "incorrect eligible negative rate or Wilson interval")
                        else:
                            require(recorded["rate"] is None and recorded["wilson95"] is None,
                                    "zero eligible negatives must have unknown rate")
        for seed in SEEDS:
            require({k:v for k,v in store[seed]["data_hashes"].items() if k != "train"} ==
                    {k:v for k,v in store[SEEDS[0]]["data_hashes"].items() if k != "train"},
                    "unmatched held-out cohort")
        require(len({r["data_hashes"]["train"] for r in store.values()}) == 5, "reused fit cohort")
    for seed in SEEDS:
        a, b = prior[seed]["data_hashes"], fresh[seed]["data_hashes"]
        require(a["train"] == b["train"] and
                not ({v for k,v in a.items() if k != "train"} & {v for k,v in b.items() if k != "train"}),
                "finalist calibration/test not fresh")
        original = {r["arm"]: r for r in prior[seed]["rows"]}
        f = {r["arm"]: r for r in fresh[seed]["rows"]}
        require(all(f[a]["fitted_weights_sha256"] == original[a]["fitted_weights_sha256"]
                    for a in ("D", "D_match", "E")),
                "finalist did not reproduce original deterministic training fit")
        require(all(f["D"]["profiles"][k]["calibrated_confusion"] ==
                    f["F"]["profiles"][k]["calibrated_confusion"] for k in CORRELATION_TESTS),
                "frozen auxiliary heads changed primary outcomes")
    print("Verified 40 primary fits/controls and 25 fresh finalist fits/controls; "
          "zero unsupported calibrated links and all wholly missing panels abstain.")
    print("| Finalist | Seed | Profile | False links/eligible negatives | Wilson 95% | Linked recall |")
    print("| --- | ---: | --- | ---: | ---: | ---: |")
    for seed in SEEDS:
        for row in fresh[seed]["rows"]:
            for profile in CORRELATION_PROFILES:
                selected = [m for k,m in row["profiles"].items() if k.startswith(profile+"/")]
                n, fp, _, interval = eligible_statistics(selected)
                support = sum(sum(m["calibrated_confusion"][4]) for m in selected)
                tp = sum(m["calibrated_confusion"][4][4] for m in selected)
                band = f"{interval[0]:.4f}–{interval[1]:.4f}" if interval else "unknown"
                recall = f"{tp}/{support}" if support else "unknown"
                print(f"| {row['arm']} | {seed} | {profile} | {fp}/{n} | {band} | {recall} |")
    print("Calibration gates are not guarantees on held-out false links or native telemetry.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=("transfer", "workstation", "vigil", "patrol",
                                         "patrol_higher_miss", "patrol_compare", "correlation"))
    parser.add_argument("path", type=Path)
    args = parser.parse_args()
    if args.kind == "transfer":
        transfer(args.path)
    elif args.kind == "patrol_compare":
        patrol_compare(args.path)
    elif args.kind == "correlation":
        correlation(args.path)
    else:
        policies(args.path, args.kind, args.kind.startswith("patrol"))
