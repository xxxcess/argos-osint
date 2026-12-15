"""Evaluate frozen non-installable weights with the offline NumPy scorer."""
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bbk-trainer' / 'neural'))
from sampled_policy import batch, forward, LENSES


def predict(trainer, model, payload, sidecar=None, diagnostics=None):
    raw = model.read_bytes()
    report = json.loads((model.parent / 'qualification.json').read_text())
    frozen = json.loads(raw)
    if (hashlib.sha256(raw).hexdigest() != report['research_sha256']
            or frozen['fixtures_sha256'] != report['fixtures_sha256']
            or frozen['threshold'] != report['threshold']):
        raise ValueError('frozen checkpoint and evaluation report do not match')
    params = {key: np.array(value) for key, value in frozen['parameters'].items()}
    command = [trainer, 'encode-sampled']
    if sidecar is not None:
        command.extend(('--diagnostics', sidecar))
    output = subprocess.run(command, input=payload, capture_output=True,
                            check=True, timeout=120).stdout
    predictions = []
    for line in output.splitlines():
        row = json.loads(line)
        choice = dict(id=row['id'], lens='abstain', fields=[], verified=False)
        best = -math.inf
        scores = []
        for ex in row['examples']:
            # Neither verification nor the names are features.
            data = batch([dict(examples=[dict(input=ex['input'], useful=False)])])
            score = float(forward(params, data)[0])
            if not math.isfinite(score):
                raise ValueError('nonfinite score')
            lens = ex['input']['fields']['lens']
            threshold = frozen['threshold'][LENSES.index(lens)]
            if diagnostics is not None:
                scores.append(dict(lens=lens, logit=score, cutoff=threshold,
                                   margin=score - threshold, above_threshold=score > threshold))
            if score > threshold and score > best:
                best = score
                choice.update(lens=lens, fields=ex['roles'], verified=ex['verified'])
        if diagnostics is not None:
            stage = ('selected' if choice['lens'] != 'abstain'
                     else 'all_scores_below_threshold' if scores else 'no_observation')
            diagnostics.append(dict(id=row['id'], score_calls=len(scores),
                                    stage=stage, scores=scores))
        predictions.append(json.dumps(choice))
    return '\n'.join(predictions)
