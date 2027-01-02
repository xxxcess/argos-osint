"""BBK V4 paired experiment, offline only. See board.md for the protocol."""
import argparse
import json
import random
import subprocess
import sys
from pathlib import Path

import torch

NEURAL = Path(__file__).resolve().parents[1] / 'bbk-trainer' / 'neural'
sys.path.insert(0, str(NEURAL))

import discovery_v2_moe as search
import learning_benchmark as bench
import outcome_train as ppo
import runner
from features import MAX_ACTIONS
import workstation_pack as pack

MODES = bench.MODES
ARMS = ('moe', 'ppo', 'layered')
PROBE_SEED = 610867
PPO_SEED = 961083
MATCH_SEED = 638293
PAIRS = 72
ROLLOUT_PAIRS = 36


def write(path, data):
    path.write_text(json.dumps(data, allow_nan=False, indent=2) + '\n')


def prepare(trainer, root):
    """Retrain the current primary-seed MoE recipe without changing any packs."""
    encoder = root / 'encoder.pt'
    _, backbone = pack.fit(trainer, encoder, pack.FIT_SEED)
    _, head = pack.fit(trainer, root / 'moe.pt', pack.TRAINING_SEED, encoder=encoder)
    write(root / 'fit.json', {'backbone': backbone, 'head': head})
    ppo.collect_rollouts(trainer, PPO_SEED, ROLLOUT_PAIRS, root / 'moe.pt',
                         root / 'rollout.jsonl', 'all', opponent=None,
                         squads=False, centralized=False)


@torch.no_grad()
def local_credit(policy, data, groups):
    """Cross-fit the critic by paired start, preserving both seats in each fold."""
    observed = torch.full((len(data.labels), runner.VALUE_FEATURES), float('nan'))
    prior = torch.zeros_like(data.frames.legal, dtype=torch.float32)
    fold = torch.full_like(data.labels, -1)
    for (game, _), rows in data.sequences.items():
        # Three modes per cycle, two seats per start.
        fold[rows] = (game // (2 * len(MODES))) % 2
    for index, logits, features in ppo.rollout_chunks(policy, data, groups, with_value_features=True):
        observed[index] = features
        prior[index] = logits.log_softmax(-1).mul(.5).exp()
    keep = data.labels >= 0
    if (fold[keep] < 0).any() or not torch.isfinite(observed[keep]).all():
        raise ValueError('incomplete observation replay')
    predictions = torch.zeros_like(data.returns)
    for split in (0, 1):
        train_rows = torch.where(keep & (fold != split))[0]
        test_rows = keep & (fold == split)
        with torch.enable_grad():
            value = ppo.ValueHead()
            opt = torch.optim.AdamW(value.parameters(), lr=ppo.VALUE_LEARNING_RATE)
            for _ in range(4):
                for batch in train_rows[torch.randperm(len(train_rows))].split(128):
                    loss = torch.nn.functional.mse_loss(value(observed[batch]), data.returns[batch])
                    opt.zero_grad(set_to_none=True)
                    loss.backward()
                    opt.step()
        predictions[test_rows] = value(observed[test_rows])
    data.advantages[keep] = data.returns[keep] - predictions[keep]
    return prior, float(data.advantages[keep].square().mean())


def ap_weight(path, labels):
    """A costlier commitment demands more evidence to deviate from imitation."""
    weights = torch.ones((len(labels), MAX_ACTIONS))
    count = 0
    with path.open() as stream:
        for row in map(json.loads, stream):
            if row['event'] != 'decision':
                continue
            count += 1
            available = max(1, row['observation']['unit']['ap'])
            for slot, action in enumerate(row['actions']):
                weights[count, slot] += 3 * min(1, action['ap_cost'] / available)
    if count != len(labels) - 1:
        raise ValueError('AP ledger does not align with decisions')
    return weights


def guided_epoch(policy, data, groups, optimizer, prior, weights):
    divergence = steps = choices = 0
    for index, logits, _ in ppo.rollout_chunks(policy, data, groups, with_value_features=False):
        loss, _ = ppo.clipped_loss(logits, data.labels[index], data.behavior_logp[index],
                                   data.advantages[index])
        # Squared Hellinger distance on the legal action distribution. Compute
        # square roots in log space so masked logits have finite gradients.
        delta = logits.log_softmax(-1).mul(.5).exp() - prior[index]
        penalty = 0.5 * (weights[index] * delta.square()).sum(-1).mean()
        optimizer.zero_grad(set_to_none=True)
        (loss + .3 * penalty).backward()
        torch.nn.utils.clip_grad_norm_(policy.parameters(), 1., error_if_nonfinite=True)
        optimizer.step()
        divergence += penalty.detach().item() * len(index)
        choices += len(index)
        steps += 1
    return {'optimizer_steps': steps, 'choices': choices, 'weighted_hellinger2': divergence / choices}


def train(trainer, root):
    rollout = root / 'rollout.jsonl'
    data = ppo.load_rollouts(rollout, ROLLOUT_PAIRS, 'all')
    weights = ap_weight(rollout, data.labels)
    training = {'sha256': pack.sha256(rollout), 'choices': data.available_decisions,
                'outcomes': data.outcomes}
    for name in ('ppo', 'layered'):
        torch.manual_seed(PPO_SEED)
        rng = random.Random(PPO_SEED)
        policy = runner.load_checkpoint(root / 'moe.pt', bench.VARIANT)
        optimizer = torch.optim.AdamW(policy.parameters(), lr=ppo.LEARNING_RATE)
        groups = runner.batches(data.sequences, rng)
        replay_error = ppo.verify_behavior(policy, data, groups)
        log = {'max_logp_error': replay_error, 'epochs': []}
        if name == 'layered':
            prior, log['critic_mse'] = local_credit(policy, data, groups)
        for _ in range(ppo.EPOCHS):
            groups = runner.batches(data.sequences, rng)
            if name == 'layered':
                epoch = guided_epoch(policy, data, groups, optimizer, prior, weights)
            else:
                epoch = ppo.train_epoch(policy, data, groups, optimizer)
            log['epochs'].append(epoch)
        training[name] = log
        runner.save_checkpoint(policy, root / f'{name}.pt', bench.VARIANT)
    if [e['optimizer_steps'] for e in training['ppo']['epochs']] != [
            e['optimizer_steps'] for e in training['layered']['epochs']]:
        raise ValueError('unequal actor update budgets')
    write(root / 'training.json', training)


@torch.inference_mode()
def probe(trainer, root):
    """Fresh-seed planner imitation on the engine's training roster pool."""
    path = root / 'probe.jsonl'
    with path.open('w') as stream:
        subprocess.run([str(trainer), 'neural-training', '--mode-suite', 'all',
                        '--games', '36', '--seed', str(PROBE_SEED)], check=True, stdout=stream)
    frames, labels, seq = runner.load_training(path)
    with path.open() as stream:
        modes = torch.tensor([-1] + [MODES.index(row['observation']['board']['mode'])
                                    for row in runner.decision_rows(stream)])
    scores = {}
    for name in ARMS:
        model = runner.load_checkpoint(root / f'{name}.pt', bench.VARIANT).eval()
        scores[name] = {}
        for mode_id, mode in enumerate(MODES):
            subset = {k: v for k, v in seq.items() if modes[v[0]] == mode_id}
            scores[name][mode] = runner.pass_sequences(
                model, frames, labels, runner.batches(subset, random.Random(PROBE_SEED)))
    write(root / 'agreement.json', {'sha256': pack.sha256(path), 'scores': scores})


SEARCH = {'games': 32, 'seed': 193729, 'budget': 64}


def evaluate_arm(trainer, root, name):
    checkpoint = root / f'{name}.pt'
    command = [str(trainer), 'benchmark-neural', '--pairs', str(PAIRS), '--seed', str(MATCH_SEED),
               '--mode-suite', 'all', '--variant', bench.VARIANT, '--python', sys.executable,
               '--worker', str(NEURAL / 'runner.py'), '--checkpoint', str(checkpoint)]
    bench.run_report(command, root / f'{name}-matches.json')
    search.benchmark(trainer, NEURAL, checkpoint, root / f'{name}-search.json', **SEARCH)


def paired_delta(first, second, mode):
    def wins(match):
        return int(match['result'] == 'gnn_win')
    diffs = [wins(b) - wins(a) for a, b in zip(first, second) if a['mode'] == mode]
    pairs = [(a + b) / 2 for a, b in zip(diffs[::2], diffs[1::2])]
    rng = random.Random(815)
    draws = sorted(sum(rng.choices(pairs, k=len(pairs))) / len(pairs) for _ in range(4000))
    return {'delta': sum(pairs) / len(pairs), 'paired_start_bootstrap95': [draws[99], draws[3899]]}


def report(trainer, root):
    evidence = {'seeds': {'matches': MATCH_SEED, 'rollout': PPO_SEED, 'probe': PROBE_SEED,
                          'search': SEARCH['seed']},
                'fits': search.read_json(root / 'fit.json'),
                'training': search.read_json(root / 'training.json'),
                'worker_sha256': pack.sha256(NEURAL / 'runner.py'),
                'trainer_sha256': pack.sha256(trainer),
                'weights_sha256': {arm: pack.sha256(root / f'{arm}.pt') for arm in ARMS},
                'modes': {mode: {} for mode in MODES}, 'discovery_v2': {}}
    probes = search.read_json(root / 'agreement.json')
    evidence['probe_sha256'] = probes['sha256']
    evidence['reports_sha256'] = {
        f'{arm}-{task}.json': pack.sha256(root / f'{arm}-{task}.json')
        for arm in ARMS for task in ('matches', 'search')}
    games = {}
    for arm in ARMS:
        scores = search.read_json(root / f'{arm}-matches.json')
        schedule = bench.paired_schedule(scores)
        if (len(schedule) != PAIRS or len(scores['matches']) != 2 * PAIRS
                or scores['seed'] != MATCH_SEED
                or not scores['evaluation']['strict_choices']
                or [entry[2] for entry in schedule] != list(MODES) * (PAIRS // 3)):
            raise ValueError('missing or invalid held-out BBK pairs')
        if arm == 'moe':
            reference = schedule
        elif schedule != reference:
            raise ValueError('mismatched BBK starting positions')
        games[arm] = scores['matches']
        for stats in scores['by_mode']:
            mode = stats['mode']
            timing = next(m for m in scores['evaluation']['modes'] if m['mode'] == mode)
            summary = {**stats, 'timing': timing, **probes['scores'][arm][mode],
                       'games': 2 * PAIRS // 3, 'win_rate': stats['gnn_wins'] / (2 * PAIRS // 3)}
            if mode != 'classic':
                field = 'objective_scores' if mode == 'discovery' else 'control_scores'
                rows = [r for r in games[arm] if r['mode'] == mode]
                summary['mean_objective_margin'] = sum(
                    (r[field][0] - r[field][1]) * (1 if r['gnn_seat'] == 'P1' else -1)
                    for r in rows) / len(rows)
            evidence['modes'][mode][arm] = summary
        indexed = search.validate_benchmark(search.read_json(root / f'{arm}-search.json'), **SEARCH)
        if arm == 'moe':
            maps = indexed
            evidence['discovery_v2']['adaptive'] = search.summarize(maps, 'adaptive')
        else:
            search.pair_runs(maps, indexed)
        evidence['discovery_v2'][arm] = search.summarize(indexed, 'neural')
    for mode in MODES:
        evidence['modes'][mode]['layered_win_delta'] = {
            arm: paired_delta(games[arm], games['layered'], mode) for arm in ('moe', 'ppo')}
    write(root / 'summary.json', evidence)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trainer', type=Path)
    parser.add_argument('root', type=Path)
    parser.add_argument('stage', choices=['prepare', 'train', 'probe', 'report', *ARMS])
    args = parser.parse_args()
    runner.configure_torch()
    args.root.mkdir(parents=True, exist_ok=True)
    if args.stage in ARMS:
        evaluate_arm(args.trainer, args.root, args.stage)
    else:
        stages = {'prepare': prepare, 'train': train, 'probe': probe, 'report': report}
        stages[args.stage](args.trainer, args.root)


if __name__ == '__main__':
    main()
