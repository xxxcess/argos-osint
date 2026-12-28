"""Warm interleaved CPU timing on the same observation and unit histories."""
import argparse
import json
from pathlib import Path
import time

import torch

import board
from features import Frame, build_frame


@torch.inference_mode()
def measure(root):
    evidence = json.loads((root / 'summary.json').read_text())
    path = root / 'probe.jsonl'
    if board.pack.sha256(path) != evidence['probe_sha256']:
        raise ValueError('planner probe changed')
    models = {}
    memory = {arm: {} for arm in board.ARMS}
    elapsed = {mode: {arm: [] for arm in board.ARMS} for mode in board.MODES}
    for arm in board.ARMS:
        weights = root / f'{arm}.pt'
        if board.pack.sha256(weights) != evidence['weights_sha256'][arm]:
            raise ValueError('timed policy differs from evaluated policy')
        models[arm] = board.runner.load_checkpoint(weights, board.bench.VARIANT).eval()
    with path.open() as stream:
        for i, row in enumerate(board.runner.decision_rows(stream)):
            mode = row['observation']['board']['mode']
            key = board.runner.unit_key(row)
            sample = Frame(*(field.unsqueeze(0) for field in build_frame(row)))
            if i == 0:
                for model in models.values():
                    for _ in range(16):
                        model(sample, 1)
            start = i % len(board.ARMS)
            for arm in board.ARMS[start:] + board.ARMS[:start]:
                model = models[arm]
                state = memory[arm].get(key)
                before = time.thread_time_ns()
                logits, memory[arm][key] = model(sample, 1, state)
                selected = int(logits.argmax())
                duration = time.thread_time_ns() - before
                if not sample.legal[0, selected]:
                    raise ValueError('illegal decision')
                elapsed[mode][arm].append(duration / 1000)
    for mode in elapsed:
        for arm, times in elapsed[mode].items():
            times.sort()
            p50, p95 = (times[(len(times) * pct - 1) // 100] for pct in (50, 95))
            elapsed[mode][arm] = {'frames': len(times), 'p50_us': p50, 'p95_us': p95}
    board.write(root / 'timing.json', elapsed)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root', type=Path)
    board.runner.configure_torch()
    measure(parser.parse_args().root)
