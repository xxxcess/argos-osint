"""Measure offline curriculum transfer on independent synthetic target cohorts.

The only BBK input is a seeded `bbk-trainer neural-training --mode-suite all`
decision export. The adapter uses unit-local observed positions and preserves
game boundaries. It ignores actions, teacher labels and game outcomes. All
anomaly labels in this experiment are separately generated proxy labels.
"""

import argparse
import hashlib
import json
from collections import defaultdict
from pathlib import Path

import numpy as np
import sklearn
from sklearn.linear_model import SGDClassifier
from sklearn.metrics import average_precision_score, f1_score
from sklearn.neural_network import MLPClassifier
from sklearn.preprocessing import StandardScaler


SCHEMA = "bbk-intelligence-transfer-v1"
SEEDS = (31, 47, 59, 71, 89)
REAL_MODES = ("classic", "control", "discovery")
MODES = (*REAL_MODES, "kingdoms", "infiltration")
DOMAINS = ("workstation", "file", "network")
PROFILES = ("complete", "intermittent", "delayed")
WINDOW = 12
REGIONS = 8
BATCH = 64
MAX_INPUT_BYTES = 128 * 1024**2
MAX_DECISION_BYTES = 512 * 1024
CLASSES = np.arange(3, dtype=np.int64)
ARMS = {
    "target_only": (),
    **{mode: (mode,) for mode in MODES},
    "classic_discovery_control": ("classic", "discovery", "control"),
    "classic_kingdoms": ("classic", "kingdoms"),
    "classic_infiltration": ("classic", "infiltration"),
    "kingdoms_infiltration": ("kingdoms", "infiltration"),
    "all": MODES,
    **{f"leave_out_{mode}": tuple(other for other in MODES if other != mode) for mode in MODES},
}


def load_decision_export(path):
    """Read only the typed unit-local observations from the trainer's JSONL."""
    if not path.is_file() or not 0 < path.stat().st_size <= MAX_INPUT_BYTES:
        raise ValueError("expected a nonempty trainer export up to 128 MiB")
    game_modes = {}
    turns_by_game = defaultdict(dict)
    fingerprint = hashlib.sha256()
    with path.open("rb") as file:
        while line := file.readline(MAX_DECISION_BYTES + 1):
            if len(line) > MAX_DECISION_BYTES:
                raise ValueError("trainer decision exceeds 512 KiB")
            fingerprint.update(line)
            decision = json.loads(line)
            if decision.get("event") != "decision" or "teacher" not in decision:
                raise ValueError("expected a unit-local planner decision export")
            observation = decision["observation"]
            board = observation["board"]
            game = decision["game"]
            turn = board["completed_turns"]
            mode = board["mode"]
            if (type(game) is not int or game < 0 or type(turn) is not int or turn < 0
                    or observation["ruleset"] != 4 or mode not in REAL_MODES):
                raise ValueError("expected seeded V4 observations")
            if game_modes.setdefault(game, mode) != mode:
                raise ValueError("a game cannot span multiple curriculum modes or exports")
            # One available unit-local observation per turn. Hidden board data
            # is never reconstructed by combining decisions across units.
            if turn in turns_by_game[game]:
                continue
            cells = [unit["cell"] for unit in observation["units"]]
            if not cells or len(cells) > 12:
                raise ValueError("invalid unit-local board projection")
            counts = np.zeros(REGIONS, dtype=np.float32)
            for cell in cells:
                x, y = cell
                if any(type(coordinate) is not int or not 0 <= coordinate < 14 for coordinate in cell):
                    raise ValueError("invalid V4 board coordinate")
                region = x * 4 // 14 + y * 2 // 14 * 4
                counts[region] += 1
            turns_by_game[game][turn] = counts
    traces = {mode: [] for mode in REAL_MODES}
    for game, turns in turns_by_game.items():
        if len(turns) >= WINDOW:
            frames = [turns[turn] for turn in sorted(turns)]
            traces[game_modes[game]].append(np.stack(frames))
    if any(len(members) < 2 for members in traces.values()):
        raise ValueError("need at least two complete observation windows in each mode")
    return traces, fingerprint.hexdigest()


def observed_frame(rng, mode, domain, trace, shifted):
    """Create a source-family count proxy with a separately injected label."""
    home = rng.integers(REGIONS)
    if trace is not None:
        start = int(rng.integers(len(trace) - WINDOW + 1))
        counts = trace[start:start + WINDOW].copy()
        home = int(counts[:8].sum(axis=0).argmax())
    else:
        average = {"workstation": 3, "file": 2, "network": 5}[domain]
        if mode == "kingdoms":
            average += 2
        rate = rng.uniform(1, average + 1)
        size = rng.poisson(rate, WINDOW)
        chosen = (home + (rng.random(WINDOW) < .18)) % REGIONS
        counts = np.zeros((WINDOW, REGIONS), dtype=np.float32)
        counts[np.arange(WINDOW), chosen] = size

    # Ordinary role/workload changes and coincidental bursts supply negatives.
    if rng.random() < (.28 if shifted else .18):
        t = rng.integers(2, WINDOW)
        counts[t, (home + int(rng.integers(1, REGIONS))) % REGIONS] += rng.integers(1, 5)
    label = int(rng.choice(CLASSES, p=(.70, .15, .15)))
    onset = int(rng.integers(8, 11)) if shifted else 8
    for t in range(onset, WINDOW):
        if label == 1:
            increment = t - onset + 1 if mode == "infiltration" else int(rng.integers(2, 5))
            counts[t, home] += increment
        if label == 2:
            amount = counts[t].sum()
            counts[t].fill(0)
            counts[t, (home + 4) % REGIONS] = max(amount, 1)
    return counts, label


def features(counts, rng, profile):
    """Apply arrival-time visibility before extracting numeric features."""
    observed = np.ones(WINDOW, dtype=bool)
    if profile == "intermittent":
        observed = rng.random(WINDOW) >= .25
    if profile == "delayed":
        arrivals = np.arange(WINDOW) + rng.integers(0, 3, WINDOW)
        observed = arrivals < WINDOW
    counts = np.where(observed[:, None], counts, 0)
    reference = counts[:8].sum(axis=0) / max(1, observed[:8].sum())
    deviation = (counts[8:] - reference) * observed[8:, None]
    return np.concatenate((
        counts.ravel(), observed.astype(np.float32),
        counts.sum(axis=1), abs(deviation).sum(axis=1),
        [np.sum(counts[8:, reference == 0])],
    )), float(observed.mean())


def cohort(seed, size, domain, profile, modes=(), traces=None, shifted=False):
    rng = np.random.default_rng(seed)
    observations, labels, coverages = [], [], []
    for row in range(size):
        mode = modes[row % len(modes)] if modes else domain
        choices = traces.get(mode) if traces else None
        trace = choices[int(rng.integers(len(choices)))] if choices else None
        counts, label = observed_frame(rng, mode, domain, trace, shifted)
        availability = PROFILES[row % len(PROFILES)] if profile == "mixed" else profile
        observation, coverage = features(counts, rng, availability)
        observations.append(observation)
        labels.append(label)
        coverages.append(coverage)
    return np.asarray(observations, dtype=np.float32), np.asarray(labels, dtype=np.int64), float(np.mean(coverages))


def train(source, adaptation, seed):
    """Fit an encoder on donor data, freeze it, then fit the same target head."""
    source_x, source_y, _ = source
    target_x, target_y, _ = adaptation
    normalizer = StandardScaler().fit(source_x)
    source_x = normalizer.transform(source_x)
    encoder = MLPClassifier(
        hidden_layer_sizes=(16,), activation="tanh", batch_size=BATCH,
        shuffle=False, random_state=seed, max_iter=1,
    )
    rng = np.random.default_rng(seed)
    for _ in range(6):
        order = rng.permutation(len(source_y))
        encoder.partial_fit(source_x[order], source_y[order], classes=CLASSES)

    def encode(raw):
        return np.tanh(normalizer.transform(raw) @ encoder.coefs_[0] + encoder.intercepts_[0])

    target_encoded = encode(target_x)
    head = SGDClassifier(
        loss="log_loss", learning_rate="constant", eta0=.025,
        shuffle=False, random_state=seed,
    )
    for _ in range(4):
        order = rng.permutation(len(target_y))
        for start in range(0, len(order), BATCH):
            batch = order[start:start + BATCH]
            head.partial_fit(target_encoded[batch], target_y[batch], classes=CLASSES)

    def probabilities(raw):
        return head.predict_proba(encode(raw))

    identity = hashlib.sha256()
    for parameters in (normalizer.mean_, normalizer.scale_, encoder.coefs_[0], encoder.intercepts_[0], head.coef_, head.intercept_):
        identity.update(parameters.tobytes())
    return probabilities, identity.hexdigest()


def digest(cohort_data):
    features, labels, _ = cohort_data
    return hashlib.sha256(features.tobytes() + labels.tobytes()).hexdigest()


def evaluate(predict, calibration, tests):
    x, y, _ = calibration
    benign = 1 - predict(x)[y == 0, 0]
    cut = float(np.quantile(benign, .95, method="higher"))
    metrics = {}
    for name, (values, labels, coverage) in tests.items():
        probabilities = predict(values)
        scores = 1 - probabilities[:, 0]
        alerts = scores > cut
        predicted = np.where(alerts, 1 + probabilities[:, 1:].argmax(axis=1), 0)
        metrics[name] = {
            "average_precision": float(average_precision_score(labels > 0, scores)),
            "anomaly_macro_f1": float(f1_score(labels, predicted, labels=[1, 2], average="macro", zero_division=0)),
            "recall": float(alerts[labels > 0].mean()),
            "benign_episode_fpr": float(alerts[labels == 0].mean()),
            "false_alerts": int((alerts & (labels == 0)).sum()),
            "true_alerts": int((alerts & (labels > 0)).sum()),
            "benign_episodes": int((labels == 0).sum()),
            "anomalous_episodes": int((labels > 0).sum()),
            "observed_window_fraction": coverage,
        }
    return cut, metrics


def run(args, traces, donor_digest):
    rows = []
    cohort_receipts = {}
    for domain in args.domains:
        namespace = DOMAINS.index(domain) * 1_000_000
        calibration = cohort(namespace + 65_000, args.test_examples, domain, "mixed", shifted=True)
        tests = {
            f"{profile}/shift_{shift}": cohort(
                namespace + 75_000 + index * 100 + shift,
                args.test_examples, domain, profile, shifted=True,
            )
            for index, profile in enumerate(PROFILES) for shift in (1, 2)
        }
        cohort_receipts[domain] = {name: digest(c) for name, c in {"calibration": calibration, **tests}.items()}
        for seed in SEEDS[:args.seeds]:
            adaptation = cohort(namespace + 30_000 + seed, args.examples, domain, "mixed")
            baseline = None
            for arm in args.arms:
                donor = cohort(namespace + 10_000 + seed, args.examples, domain, "mixed", ARMS[arm], traces)
                predict, weights = train(donor, adaptation, seed)
                cut, metrics = evaluate(predict, calibration, tests)
                if arm == "target_only":
                    baseline = metrics
                rows.append({
                    "domain": domain,
                    "seed": seed,
                    "arm": arm,
                    "modes": list(ARMS[arm]),
                    "donor_sha256": digest(donor),
                    "adaptation_sha256": digest(adaptation),
                    "fitted_weights_sha256": weights,
                    "calibrated_threshold": cut,
                    "tests": metrics,
                    "average_precision_delta_vs_target_only": {
                        name: row["average_precision"] - baseline[name]["average_precision"]
                        for name, row in metrics.items()
                    },
                })
    return {
        "schema": SCHEMA,
        "evidence_scope": "synthetic_transfer_only",
        "numpy": np.__version__,
        "scikit_learn": sklearn.__version__,
        "source_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "bbk_decisions_sha256": donor_digest,
        "bbk_games_by_mode": {mode: len(members) for mode, members in traces.items()},
        "donor_examples_per_fit": args.examples,
        "adaptation_examples_per_fit": args.examples,
        "encoder_updates_per_fit": 6 * args.examples // BATCH,
        "adapter_updates_per_fit": 4 * args.examples // BATCH,
        "data_hashes": cohort_receipts,
        "donor_basis": {"classic": "observed_BBK_V4_windows", "control": "observed_BBK_V4_windows",
                        "discovery": "observed_BBK_V4_windows", "kingdoms": "procedural_proxy",
                        "infiltration": "procedural_proxy", "target_only": "procedural_target"},
        "rows": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decisions", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--examples", type=int, default=512)
    parser.add_argument("--test-examples", type=int, default=512)
    parser.add_argument("--seeds", type=int, choices=range(1, len(SEEDS) + 1), default=len(SEEDS))
    parser.add_argument("--domains", nargs="+", choices=DOMAINS, default=DOMAINS)
    parser.add_argument("--arms", nargs="+", choices=tuple(ARMS), default=tuple(ARMS))
    args = parser.parse_args()
    if not BATCH <= args.examples <= 4_096 or args.examples % BATCH or not 128 <= args.test_examples <= 4_096:
        parser.error(f"examples must be a multiple of {BATCH} up to 4096 and test examples must be in 128..4096")
    if len(set(args.arms)) != len(args.arms) or len(set(args.domains)) != len(args.domains):
        parser.error("domains and arms must be unique")
    if args.output.resolve() == args.decisions.resolve():
        parser.error("write the report to a different file from the BBK export")
    args.arms = ("target_only", *(arm for arm in args.arms if arm != "target_only"))
    traces, source = load_decision_export(args.decisions)
    report = run(args, traces, source)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
