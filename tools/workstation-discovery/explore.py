"""Selective local discovery of asymmetric tails and curved relationships in numeric CSVs."""

import argparse
import csv
import json
import time
from pathlib import Path

import numpy as np
from scipy.stats import binom
from sklearn.decomposition import PCA
from sklearn.preprocessing import StandardScaler

from projection import View, pursue
from scagnostics import select_pairs
from shift import nominate, validate_shift

THRESHOLD = 3.25


def _residuals(fit, values):
    center = np.median(fit, axis=0)
    mad = 1.4826 * np.median(np.abs(fit - center), axis=0)
    spread = np.where(mad > 1e-9, mad, np.maximum(fit.std(axis=0), 1e-9))
    return (values - center) / spread, center, spread


def _direction(values, n, name, detail):
    dev, center, spread = _residuals(values[:n], values)
    high = int((dev[:n] > THRESHOLD).sum())
    low = int((dev[:n] < -THRESHOLD).sum())
    sign = 1 if high >= low else -1
    signed = sign * dev
    hits, opposite = max(high, low), min(high, low)
    strength = float(
        np.mean(np.clip(signed[:n] - THRESHOLD, 0, 4))
        - np.mean(np.clip(-signed[:n] - THRESHOLD, 0, 4))
    )
    eligible = (
        max(5, int(np.ceil(0.01 * n))) <= hits <= 0.2 * n and hits >= 3 * opposite
    )
    return {
        "view": name,
        "feature": detail,
        "center": float(center),
        "scale": float(spread),
        "sign": sign,
        "hits": hits,
        "opposite": opposite,
        "strength": strength,
        "eligible": eligible,
    }, signed


def _validate(chosen, n, n_train):
    """Check a signed tail on separate data and screen continuous skew."""
    info, signed, _ = chosen
    calibration = signed[n:n_train]
    hits = int((calibration > THRESHOLD).sum())
    opposite = int((calibration < -THRESHOLD).sum())
    p = float(binom.sf(hits - 1, hits + opposite, 0.5))
    # A long right tail alone can satisfy the sign check. Require evidence
    # of a second concentration beyond the shoulder on all training rows.
    selected = signed[:n_train]
    width = 1.25
    near = int(((selected > THRESHOLD - width) & (selected <= THRESHOLD)).sum())
    excess = selected[selected > THRESHOLD] - THRESHOLD
    if excess.size:
        _, bins = np.unique(np.floor(excess / width), return_counts=True)
        peak = int(bins.max())
    else:
        peak = 0
    accepted = bool(
        max(5, np.ceil(len(calibration) * 0.01)) <= hits <= 0.20 * len(calibration)
        and p <= 0.05
        and peak >= max(near, 0.35 * len(excess))
    )
    return accepted, {
        "candidate": info,
        "hits": hits,
        "opposite": opposite,
        "sign_tail_probability": p,
        "shoulder_count": near,
        "peak_count": peak,
        "tail_count": len(excess),
    }


def _screen(z):
    """Cheap training-only probe for a nonlinear relationship."""
    squares = StandardScaler().fit_transform(z**2)
    quadratic = np.abs(squares.T @ z / len(z))
    linear = np.abs(z.T @ z / len(z))
    np.fill_diagonal(quadratic, 0)
    return float(quadratic.max()), bool(
        np.any((quadratic > 0.55) & (quadratic > linear + 0.20))
    )


def _relationships(z, n, names, seed):
    pairs = select_pairs(z[:n], seed=seed, max_pairs=24)
    relations, candidates = [], []
    for i, j, rank, diagnostic in pairs[:4]:
        record = {
            "pair": [names[i], names[j]],
            "score": rank,
            "diagnostics": diagnostic,
            "models": [],
        }
        relations.append(record)
        for u, v in ((i, j), (j, i)):
            # A quadratic IRLS fit makes a candidate in original field names.
            a = np.column_stack([np.ones(n), z[:n, u], z[:n, u] ** 2])
            if np.linalg.matrix_rank(a) < 3:
                continue
            y = z[:n, v]
            w = np.ones(n)
            for _ in range(6):
                beta = np.linalg.lstsq(a * w[:, None], y * w, rcond=None)[0]
                error = y - a @ beta
                cutoff = max(1e-9, 2 * np.median(np.abs(error)))
                w = np.sqrt(cutoff / np.maximum(cutoff, np.abs(error)))
            scale = float(np.median(np.abs(error)))
            base = float(np.median(np.abs(y - np.median(y))))
            if scale < 1e-8 or scale >= 0.6 * base:
                continue
            formula = {
                "predictor": names[u],
                "response": names[v],
                "standardized_coefficients": beta.tolist(),
                "relative_med_abs_error": scale / base,
            }
            record["models"].append(formula)
            residual = z[:, v] - np.polynomial.polynomial.polyval(z[:, u], beta)
            info, signed = _direction(residual, n, "relationship", formula)
            candidates.append(
                (info, signed, np.column_stack((z[:, u], z[:, v], signed)))
            )
    return pairs, relations, candidates


def _fields(names):
    if not (
        2 <= len(names) <= 64
        and all(isinstance(k, str) and k.strip() for k in names)
        and len(set(names)) == len(names)
    ):
        raise ValueError(
            "Select 2–64 unique numeric fields. Exclude identifiers and labels."
        )


def discover(
    train,
    test,
    fields=None,
    seed=42,
    relationships="auto",
    neighborhoods=False,
    *,
    legacy=False,
):
    """Fit on training rows only and return held-out scores, flags, geometry and audit."""
    start = last = time.perf_counter()
    stages = []

    def stage(name, decision, reason, **facts):
        nonlocal last
        now = time.perf_counter()
        stages.append(
            dict(
                stage=name,
                decision=decision,
                reason=reason,
                elapsed_ms=(now - last) * 1000,
                **facts,
            )
        )
        last = now

    train, test = np.asarray(train, float), np.asarray(test, float)
    if (
        train.ndim != 2
        or test.ndim != 2
        or train.shape[1] != test.shape[1]
        or not 40 <= len(train) <= 4096
        or not 1 <= len(test) <= 4096
        or not np.isfinite(train).all()
        or not np.isfinite(test).all()
    ):
        raise ValueError(
            "Need matching finite matrices, 40–4096 train and 1–4096 test rows."
        )
    names = (
        list(fields) if fields is not None else [f"x{i}" for i in range(train.shape[1])]
    )
    _fields(names)
    if len(names) != train.shape[1] or relationships not in ("auto", "on", "off"):
        raise ValueError("Check field count and relationship mode.")
    n_train = len(train)
    n = n_train - n_train // 3
    usable = np.flatnonzero(np.ptp(train[:n], axis=0) > 0)
    if len(usable) < 2:
        raise ValueError("Need at least two varying fields in the fitting portion.")
    columns = [names[i] for i in usable]
    x = np.vstack((train, test))[:, usable]
    scaler = StandardScaler().fit(x[:n])
    z = scaler.transform(x)
    raw, _, _ = _residuals(z[:n], z)
    raw_scores = np.max(np.abs(raw[n_train:]), axis=1)
    candidates = []
    for k, field in enumerate(columns):
        info, signed = _direction(z[:, k], n, "raw", {"field": field})
        candidates.append((info, signed, z[:, :3]))
    stage("raw", "run", "Keep all varying fields as the fallback.", count=len(columns))

    pca = PCA(n_components=min(3, len(columns)), svd_solver="full").fit(z[:n])
    profile = pca.transform(z[n_train:])
    stage(
        "pca",
        "run",
        "Profile dominant variation.",
        explained=pca.explained_variance_ratio_.tolist(),
        axes=pca.components_.tolist(),
    )
    directions, excess, searched = pursue(z[:n], seed)
    projected = z @ directions
    for k, direction in enumerate(directions.T):
        weights = {name: float(w) for name, w in zip(columns, direction) if w != 0}
        info, signed = _direction(
            projected[:, k], n, "pursuit", {"axis": k + 1, "weights": weights}
        )
        candidates.append((info, signed, projected))
    stage(
        "pursuit",
        "run",
        "Check bounded sparse contrasts for rare tails.",
        examined=searched,
        excess=excess,
        axes=directions.T.tolist(),
    )

    probe, curved = _screen(z[:n]) if relationships == "auto" else (None, False)
    if relationships == "on" or curved:
        pairs, relations, extra = _relationships(z, n, columns, seed)
        candidates.extend(extra)
        stage(
            "scagnostics",
            "run",
            "Explicit request."
            if relationships == "on"
            else "Quadratic association exceeds the linear signal.",
            probe=probe,
            examined=len(pairs),
            relationships=relations,
        )
    else:
        stage(
            "scagnostics",
            "skip",
            "Disabled."
            if relationships == "off"
            else "No strong quadratic association.",
            probe=probe,
        )

    # Select exactly one signed direction before looking at calibration rows.
    eligible = [item for item in candidates if item[0]["eligible"]]
    nomination = None
    if legacy:
        chosen = (
            max(eligible, key=lambda item: item[0]["strength"]) if eligible else None
        )
    else:
        nomination = nominate(eligible, n)
        chosen = nomination[0] if nomination else None
    accepted = False
    evidence = {
        "tested": len(candidates),
        "screen_threshold": THRESHOLD,
        "eligible": len(eligible),
        "threshold": THRESHOLD,
    }
    if chosen is not None:
        info, signed, geometry = chosen
        accepted, facts = (
            _validate(chosen, n, n_train)
            if legacy
            else validate_shift(nomination, n, n_train)
        )
        evidence.update(facts)
    if accepted:
        scores, coords, route = signed[n_train:], geometry[n_train:], info["view"]
        flags = scores > evidence["threshold"]
        reason = "The same side has excess tail observations in calibration."
    else:
        scores, coords, route = raw_scores, z[n_train:, :3], "raw"
        flags = np.zeros(len(test), dtype=bool)
        reason = (
            "The candidate failed calibration or tail concentration checks."
            if chosen is not None
            else "No fitted minority component had enough separation and support."
            if eligible
            else "No direction met the minimum training support and asymmetry."
        )
    stage(
        "calibration",
        "accept" if accepted else "abstain",
        evidence.pop("reason", reason),
        **evidence,
    )

    neighborhood = None
    if neighborhoods:
        model = View("umap", seed).fit(x[:n])
        c, g = model.transform(x[n_train:])
        neighborhood = {"coords": c, "groups": g}
        stage(
            "neighborhoods",
            "run",
            "Requested UMAP and HDBSCAN for inspection only.",
            **model.info,
        )
    else:
        stage("neighborhoods", "skip", "No neighborhood request.")
    if not (np.isfinite(scores).all() and np.isfinite(coords).all()):
        raise ValueError("Unstable numeric range. Rescale the selected fields.")
    report = {
        "fields": names,
        "varying_fields": columns,
        "seed": int(seed),
        "validation": "legacy" if legacy else "mixture",
        "fitting_rows": n,
        "calibration_rows": n_train - n,
        "scored_rows": len(test),
        "route": route,
        "accepted": accepted,
        "flagged": int(flags.sum()),
        "stages": stages,
        "training_mean": scaler.mean_.tolist(),
        "training_scale": scaler.scale_.tolist(),
        "elapsed_ms": (time.perf_counter() - start) * 1000,
    }
    return {
        "scores": scores,
        "flags": flags,
        "coords": coords,
        "raw_scores": raw_scores,
        "pca_coords": profile,
        "neighborhood": neighborhood,
        "report": report,
    }


def analyze(path, fields, out, seed=42, relationships="auto", neighborhoods=False):
    """Inspect a headered CSV in source order, reserving its second half for scoring."""
    path, out = Path(path), Path(out)
    _fields(fields)
    if out.exists():
        raise FileExistsError(out)
    with path.open(encoding="utf-8-sig", newline="") as f:
        reader = csv.DictReader(f)
        if not reader.fieldnames or any(
            reader.fieldnames.count(k) != 1 for k in fields
        ):
            raise ValueError(
                "Each selected field must appear exactly once in the header."
            )
        data = []
        for i, row in enumerate(reader, 1):
            if i > 8192:
                raise ValueError(
                    "Choose a representative sample of at most 8192 records."
                )
            try:
                data.append([float(row[k]) for k in fields])
            except (TypeError, ValueError) as e:
                raise ValueError(
                    f"Non-numeric or missing selected value in record {i}"
                ) from e
    n = len(data) // 2
    result = discover(data[:n], data[n:], fields, seed, relationships, neighborhoods)
    report = result["report"]
    audit = json.dumps(report, indent=2, allow_nan=False)
    out.mkdir(parents=True, exist_ok=False)
    with (out / "ranked.csv").open("w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(
            [
                "rank",
                "record_number",
                "flag",
                "score",
                "raw_score",
                "x",
                "y",
                "z",
                "pc1",
                "pc2",
                "pc3",
            ]
        )
        for rank, i in enumerate(np.argsort(-result["scores"], kind="stable"), 1):
            axes = [
                (result[key][i].tolist() + [""] * 3)[:3]
                for key in ("coords", "pca_coords")
            ]
            writer.writerow(
                [
                    rank,
                    n + int(i) + 1,
                    int(result["flags"][i]),
                    result["scores"][i],
                    result["raw_scores"][i],
                    *axes[0],
                    *axes[1],
                ]
            )
    if neighborhoods:
        with (out / "neighborhoods.csv").open("w", newline="") as f:
            writer = csv.writer(f)
            writer.writerow(["record_number", "x", "y", "z", "group"])
            v = result["neighborhood"]
            for i, (p, g) in enumerate(zip(v["coords"], v["groups"]), n + 1):
                writer.writerow([i, *p, int(g)])
    (out / "fit.json").write_text(audit + "\n", encoding="utf-8")
    return report


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("csv", type=Path)
    cli.add_argument("--fields", nargs="+", required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--seed", type=int, default=42)
    cli.add_argument("--relationships", choices=("auto", "on", "off"), default="auto")
    cli.add_argument("--neighborhoods", action="store_true")
    args = cli.parse_args()
    report = analyze(
        args.csv,
        args.fields,
        args.out,
        args.seed,
        args.relationships,
        args.neighborhoods,
    )
    print(
        report["route"],
        "accepted" if report["accepted"] else "abstained",
        report["flagged"],
        "flags in",
        report["scored_rows"],
        "scored records",
    )
