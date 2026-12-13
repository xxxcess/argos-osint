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


def predict(trainer, model, payload):
    raw = model.read_bytes()
    report = json.loads((model.parent / 'qualification.json').read_text())
    frozen = json.loads(raw)
    if (hashlib.sha256(raw).hexdigest() != report['research_sha256']
            or frozen['fixtures_sha256'] != report['fixtures_sha256']
            or frozen['threshold'] != report['threshold']):
        raise ValueError('frozen checkpoint and evaluation report do not match')
    params = {key: np.array(value) for key, value in frozen['parameters'].items()}
    output = subprocess.run([trainer, 'encode-sampled'], input=payload, capture_output=True,
                            check=True, timeout=120).stdout
    predictions = []
    for line in output.splitlines():
        row = json.loads(line)
        choice = dict(id=row['id'], lens='abstain', fields=[], verified=False)
        best = -math.inf
        for ex in row['examples']:
            # Neither verification nor the names are features.
            data = batch([dict(examples=[dict(input=ex['input'], useful=False)])])
            score = float(forward(params, data)[0])
            if not math.isfinite(score):
                raise ValueError('nonfinite score')
            threshold = frozen['threshold'][LENSES.index(ex['input']['fields']['lens'])]
            if score > threshold and score > best:
                best = score
                choice.update(lens=ex['input']['fields']['lens'], fields=ex['roles'],
                              verified=ex['verified'])
        predictions.append(json.dumps(choice))
    return '\n'.join(predictions)
