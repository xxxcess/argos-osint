"""Matched engine runs for opening-only, repeated and sticky board routing."""
import os
from pathlib import Path
import subprocess
import sys

import board
import board_select
from reorg_board_worker import ARMS

PAIRS = 36
MATCH_SEED = 174233
SEARCH = dict(games=16, budget=64, seed=674233)
REPLICA = (374233, dict(SEARCH, seed=874233))
WORKER = Path(__file__).with_name('reorg_board_worker.py').resolve()


def run(trainer, source, output, panel):
    seed, search = (MATCH_SEED, SEARCH) if panel == "initial" else REPLICA
    dest = output / panel if panel == "replica" else output
    dest.mkdir(parents=True, exist_ok=True)
    board_select.verify(trainer, source)
    for arm in ARMS:
        checkpoint = source / ('moe.pt' if arm == 'moe' else 'layered.pt')
        for task, args in (
            ('matches', ['benchmark-neural', '--pairs', str(PAIRS), '--seed', str(seed),
                         '--mode-suite', 'all']),
            ('search', ['discovery-v2-benchmark', '--games', str(search['games']),
                        '--seed', str(search['seed']), '--budget', str(search['budget'])]),
        ):
            print(arm, task, flush=True)
            path = dest / f'{arm}-{task}.json'
            env = dict(os.environ, REORG_TRACE=str(path.with_suffix('.trace.json.gz')),
                       REORG_ARM=arm, REORG_TASK=task, REORG_FIT=str(output / 'fit.json'))
            cmd = [str(trainer), *args, '--variant', board.bench.VARIANT, '--python', sys.executable,
                   '--worker', str(WORKER), '--checkpoint', str(checkpoint)]
            with path.open('w') as stream:
                subprocess.run(cmd, stdout=stream, check=True, timeout=600, env=env)


if __name__ == '__main__':
    panel = sys.argv[4]
    if panel not in ('initial', 'replica'):
        raise ValueError('unexpected panel')
    run(*map(Path, sys.argv[1:4]), panel)
