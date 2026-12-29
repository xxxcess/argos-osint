"""Refit the complete change fallback. Use numpy 2.3.5, sklearn 1.8.0.

Run from the repository root. Only train observations enter fitting. Review
the weights and rerun native checks before replacing a bundled checkpoint.
"""
import gzip
import hashlib
import json
from pathlib import Path

import numpy as np
from sklearn.linear_model import LogisticRegression
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler

from export_studio import LENSES, contributions


def features(item, margin):
    values = [margin, *[item["lens"] == lens for lens in LENSES]]
    for key, width in (("columns", 12), ("pairs", 4)):
        matrix = np.asarray(item[key]) if item[key] else np.zeros((1, width))
        values.extend([len(item[key]), *matrix.mean(0), *matrix.std(0), *matrix.max(0)])
    return values


def main():
    data = Path("services/api-host/models/students/analysis-deep-sets.json").read_bytes()
    student = json.loads(data)
    rows, labels = [], []
    with gzip.open(Path(__file__).parent / "release/complete.jsonl.gz") as stream:
        for line in stream:
            case = json.loads(line)
            if case["split"] != "train":
                continue
            for item in case["observations"][-1]["candidate_sets"]:
                if item["eligible"]:
                    score = sum(contributions(student, item)) + student["scorer"]["bias"][0]
                    rows.append(features(item, score - student["abstain_logit"]))
                    labels.append(item["lens"] in case["verified_lenses"])
    net = make_pipeline(StandardScaler(), LogisticRegression(C=.1, max_iter=1000))
    net.fit(rows, labels)
    scale, lr = net.steps[0][1], net.steps[1][1]
    weights = lr.coef_[0] / scale.scale_
    print(json.dumps(dict(student=hashlib.sha256(data).hexdigest(),
                          bias=lr.intercept_[0] - weights @ scale.mean_,
                          weights=weights.tolist()), indent=2))


if __name__ == "__main__":
    main()
