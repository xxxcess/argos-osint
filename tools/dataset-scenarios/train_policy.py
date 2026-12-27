"""Fit a frozen research checkpoint. Export installable JSON only after qualification."""
import argparse
from collections import Counter
import hashlib
import json
import math
from pathlib import Path
import shutil
import statistics
import subprocess
import sys

import numpy as np

from encode_policy import sampled
from scenarios import VERSION

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bbk-trainer' / 'neural'))
from sampled_policy import batch, forward, LENSES, WIDTH

PARTITIONS = {'train': 80_000, 'calibration': 10_000, 'test': 10_000}
FROZEN_SEEDS = (42, 137, 2026, 4099, 98231)
MIN_LENS_COVERAGE_NUMERATOR = 7
MIN_LENS_COVERAGE_DENOMINATOR = 10
# Predeclare matched-budget optimizer arms. All use the same balanced draws,
# initialization, labels, architecture and 400 updates per seed.
OPTIMIZER_ARMS = (
    ('constant_adamw', False, 2e-3, 0.0, 0),
    ('swa_adamw', False, 2e-3, 0.0, 80),
    ('fp_hinge_light_swa', False, 2e-3, 0.05, 80),
    ('fp_hinge_strong_swa', False, 2e-3, 0.15, 80),
)
MARGINS = ('fixed', 'moderate_tail', 'tail')


def parse_seeds(raw):
    seeds = [int(part.strip()) for part in raw.split(',') if part.strip()]
    if not seeds or len(set(seeds)) != len(seeds):
        raise ValueError('seeds must be a non-empty list of unique integers')
    return tuple(seeds)


def validate(row, index):
    case = sampled(index)
    if (set(row) != {'seed', 'rows', 'split', 'examples'} or row['seed'] != index
            or row['split'] != case.split or row['rows'] != case.size):
        raise ValueError(f'unexpected case or split at {index}')
    seen = set()
    for item in row['examples']:
        observation = item['input']
        fields = observation['fields']
        lens = fields['lens']
        if (set(item) != {'input', 'useful'} or type(item['useful']) != bool
                or set(observation) != {'fields', 'context', 'evidence'}
                or len(observation['evidence']) != 8 or not fields['eligible']
                or lens not in LENSES or lens in seen or len(observation['context']) != 5
                or not math.isclose(observation['context'][0], 256 / case.size, rel_tol=1e-6)):
            raise ValueError(f'invalid proposal at {index}')
        seen.add(lens)
    return case.split


def read(path):
    data = {name: [] for name in PARTITIONS}
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for index, line in enumerate(stream):
            digest.update(line)
            row = json.loads(line)
            split = validate(row, index)
            data[split].append(row)
    if {name: len(rows) for name, rows in data.items()} != PARTITIONS:
        raise ValueError('expected the complete 100,000-case export')
    return data, digest.hexdigest()


def _forward_with_fp_hinge(params, sample, *, fp_hinge=0.0):
    """Forward/backward pass with optional asymmetric squared hinge on negative logits > -0.5."""
    if fp_hinge <= 0.0:
        return forward(params, sample, train=True)
    columns, pairs, aux, labels = sample

    def layer(key, x):
        return x @ params[key] + params[key + '_bias']

    branches = {'columns': columns, 'pairs': pairs}
    enc = {key: np.maximum(0, layer(key, x)) for key, (x, _) in branches.items()}
    pooled = [(enc[key] * weights).sum(axis=1) for key, (_, weights) in branches.items()]
    inputs = np.concatenate([*pooled, aux], axis=1)
    hidden = np.maximum(0, layer('hidden', inputs))
    scores = layer('scorer', hidden).ravel()

    grads = {}

    def backward(key, x, delta):
        d = delta.reshape(-1, delta.shape[-1])
        grads[key] = x.reshape(-1, x.shape[-1]).T @ d
        grads[key + '_bias'] = d.sum(axis=0)
        return delta @ params[key].T

    prob = 1.0 / (1.0 + np.exp(-np.clip(scores, -40.0, 40.0)))
    d_score = (prob - labels) + np.where(
        labels == 0.0, 2.0 * fp_hinge * np.maximum(0.0, scores + 0.5), 0.0
    )
    delta = (d_score / len(scores))[:, None]
    d_hidden = backward('scorer', hidden, delta) * (hidden > 0)
    d_inputs = backward('hidden', inputs, d_hidden)
    offset = 0
    for key, (x, weights) in branches.items():
        d_pool = d_inputs[:, offset:offset + WIDTH]
        offset += WIDTH
        d_enc = d_pool[:, None, :] * weights * (enc[key] > 0)
        backward(key, x, d_enc)
    return scores, grads


def fit_seeded(train_cases, *, seed, batch_size=2048, weight_decay=2e-3, cosine_lr=False,
               fp_hinge=0.0, swa_last=0, prebatched=None):
    """Deterministic matched-budget Adam/AdamW with optional FP-tail hinge and SWA."""
    rng = np.random.default_rng(seed)
    data = batch(train_cases) if prebatched is None else prebatched
    groups = []
    if batch_size is not None:
        for i in range(len(LENSES)):
            for label in (0, 1):
                group = np.flatnonzero((data[2][:, 5 + i] == 1) & (data[-1] == label))
                if not len(group):
                    raise ValueError('a training class is missing')
                groups.append(group)
        if batch_size < 4 or batch_size % 4:
            raise ValueError('batch size must be a positive multiple of four')
    params = {}
    for name, size, out in (('columns', 12, WIDTH), ('pairs', 4, WIDTH),
                            ('hidden', WIDTH * 2 + data[2].shape[1], WIDTH), ('scorer', WIDTH, 1)):
        params[name] = rng.normal(0, np.sqrt(2 / size), (size, out))
        params[name + '_bias'] = np.zeros(out)
    first = {k: np.zeros_like(v) for k, v in params.items()}
    second = {k: np.zeros_like(v) for k, v in params.items()}
    swa_sum = {k: np.zeros_like(v) for k, v in params.items()} if swa_last > 0 else None
    swa_count = 0
    total_steps = 400
    for step in range(1, total_steps + 1):
        sample = data
        if batch_size is not None:
            indices = np.concatenate([rng.choice(g, size=batch_size // 4) for g in groups])
            columns, pairs, aux, labels = data
            sample = (tuple(x[indices] for x in columns), tuple(x[indices] for x in pairs),
                      aux[indices], labels[indices])
        scores, grads = _forward_with_fp_hinge(params, sample, fp_hinge=fp_hinge)
        if not np.isfinite(scores).all():
            raise ValueError('nonfinite training logits')
        lr = (0.0015 + 0.5 * (0.015 - 0.0015) * (1.0 + math.cos(math.pi * step / total_steps))
              if cosine_lr else 0.01)
        for name, grad in grads.items():
            first[name] = .9 * first[name] + .1 * grad
            second[name] = .999 * second[name] + .001 * grad**2
            if not name.endswith('_bias') and weight_decay > 0.0:
                params[name] *= (1.0 - lr * weight_decay)
            params[name] -= lr * (first[name] / (1 - .9**step)) / (
                np.sqrt(second[name] / (1 - .999**step)) + 1e-8)
        if swa_last > 0 and step > total_steps - swa_last:
            for k in params:
                swa_sum[k] += params[k]
            swa_count += 1
    if swa_count > 0:
        return {k: swa_sum[k] / swa_count for k in params}
    return params


def calibrate_thresholds(logits, cal_batch, *, margin_type='tail'):
    """Select conservative per-lens abstention thresholds with tail-spread and sample-size margin."""
    thresholds = []
    for i in range(len(LENSES)):
        negatives = logits[(cal_batch[2][:, 5 + i] == 1) & (cal_batch[-1] == 0)]
        if not len(negatives) or not np.isfinite(negatives).all():
            raise ValueError('missing valid negative controls')
        neg_max = float(negatives.max())
        neg_p95 = float(np.percentile(negatives, 95))
        tail_spread = max(0.0, neg_max - neg_p95)
        if margin_type == 'fixed':
            margin = .5
        elif margin_type == 'moderate_tail':
            margin = max(.5, .15 * tail_spread + 1.0 / math.sqrt(len(negatives)))
        elif margin_type == 'tail':
            margin = max(.5, .35 * tail_spread + 1.5 / math.sqrt(len(negatives)))
        else:
            raise ValueError('unknown margin type')
        thresholds.append(max(1.0, neg_max + margin))
    return thresholds


def evaluate(cases, scores, threshold):
    scores = iter(scores)
    useful = [0, 0]
    unsupported = available = 0
    probes = {}
    for case in cases:
        available += any(e['useful'] for e in case['examples'])
        choices = []
        for item in case['examples']:
            score = float(next(scores))
            if not math.isfinite(score):
                raise ValueError('invalid score')
            index = LENSES.index(item['input']['fields']['lens'])
            probes.setdefault((index, item['useful']), dict(observation=item['input'], logit=score))
            if score > threshold[index]:
                choices.append((score, index, item['useful']))
        if choices:
            _, index, ok = max(choices, key=lambda choice: choice[0])
            useful[index] += ok
            unsupported += not ok
    return dict(available=available, useful=useful, unsupported=unsupported,
                abstained=len(cases) - sum(useful) - unsupported), list(probes.values())


def gates(result, probes, threshold, available_by_lens):
    lens_coverage = all(
        available_by_lens[lens] > 0
        and useful * MIN_LENS_COVERAGE_DENOMINATOR >=
        available_by_lens[lens] * MIN_LENS_COVERAGE_NUMERATOR
        for lens, useful in zip(LENSES, result['useful'], strict=True)
    )
    return dict(zero_unsupported=result['unsupported'] == 0,
                per_lens_coverage=lens_coverage,
                both_lenses=min(result['useful']) >= 10,
                coverage=sum(result['useful']) >= .70 * result['available'],
                probe_coverage=len(probes) == 4, threshold=all(1 <= value <= 20 for value in threshold))


def calibration_report(cases, logits, threshold):
    result, probes = evaluate(cases, logits, threshold)
    by_lens = Counter(e['input']['fields']['lens'] for case in cases
                      for e in case['examples'] if e['useful'])
    return dict(test=result, conditional_test_selection={
        lens: dict(useful=useful, available=by_lens[lens])
        for lens, useful in zip(LENSES, result['useful'], strict=True)},
        checks=gates(result, probes, threshold, by_lens))


def calibration_key(arm):
    """Order by held-aside calibration safety, safety margin among qualifying arms, then recall.
    Test rows and test decisions must never be passed into this function.
    """
    reports = [*arm['cross_calibration'], arm['full_calibration']]
    unsupported = sum(r['test']['unsupported'] for r in reports)
    min_recall = min(
        c['useful'] / c['available'] if c['available'] else 0.0
        for r in reports for c in r['conditional_test_selection'].values())
    qualified = all(all(r['checks'].values()) for r in reports)
    margin = arm.get('margin', 'fixed')
    margin_pref = 0 if margin == 'moderate_tail' else (1 if margin == 'tail' else 2)
    return (not qualified, unsupported, margin_pref if qualified else 0, -min_recall,
            -sum(sum(r['test']['useful']) for r in reports),
            sum(arm['threshold']))


def calibration_folds(cases):
    # Partition by deterministic hash of case ID, not proposal or lens.
    # Keeping all proposals from a row in the same fold prevents leakage.
    folds = [[], []]
    for case in cases:
        fold = hashlib.sha256(f"sampled-calibration-v1/{case['seed']}".encode()).digest()[0] % 2
        folds[fold].append(case)
    if not all(folds):
        raise ValueError('empty calibration fold')
    return folds


def select_calibrated_arm(targets, cases, seed, cal):
    """Matched optimizer and threshold ablation on calibration only.
    Both fold transfers are measured; the selected threshold is then fit on
    all calibration data. Keep every arm receipt, even when no one passes.
    """
    train_batch = batch(targets)
    folds = calibration_folds(cases)
    fold_batches = [batch(rows) for rows in folds]
    arms = []
    trained = {}
    for name, cosine_lr, weight_decay, fp_hinge, swa_last in OPTIMIZER_ARMS:
        params = fit_seeded(targets, seed=seed, batch_size=2048,
                            cosine_lr=cosine_lr, weight_decay=weight_decay,
                            fp_hinge=fp_hinge, swa_last=swa_last,
                            prebatched=train_batch)
        trained[name] = params
        logits = forward(params, cal)
        fold_logits = [forward(params, b) for b in fold_batches]
        for margin_type in MARGINS:
            threshold = calibrate_thresholds(logits, cal, margin_type=margin_type)
            cross = []
            for fit_fold in (0, 1):
                check_fold = 1 - fit_fold
                cut = calibrate_thresholds(fold_logits[fit_fold], fold_batches[fit_fold],
                                           margin_type=margin_type)
                cross.append(calibration_report(folds[check_fold], fold_logits[check_fold], cut))
            arms.append(dict(optimizer=name, margin=margin_type, threshold=threshold,
                             cross_calibration=cross,
                             full_calibration=calibration_report(cases, logits, threshold)))
    winner = min(arms, key=calibration_key)
    return trained[winner['optimizer']], winner['threshold'], winner, arms


def write(path, payload):
    path.write_text(json.dumps(payload, indent=2, allow_nan=False) + '\n', encoding='utf-8')
    return hashlib.sha256(path.read_bytes()).hexdigest()


def training_targets(cases):
    """Avoid rewarding a lucky column choice between equivalent measures.

    Retain the original grading labels in every partition. Only fitting uses
    the conservative target. Calibration and evaluation still give full
    credit for selecting the intended measure.
    """
    targets = []
    ambiguous = 0
    for case in cases:
        examples = []
        for item in case['examples']:
            observation = item['input']
            if (item['useful'] and observation['fields']['lens'] == 'change_investigation'
                    and observation['evidence'][7] == 1):
                item = dict(item, useful=False)
                ambiguous += 1
            examples.append(item)
        targets.append(dict(examples=examples))
    return targets, ambiguous


def fit_one_seed(path, seed_out, trainer, data, digest, targets, ambiguous, counts,
                 cal, test_batch, available_by_lens, seed, admission=None):
    seed_out.mkdir(parents=True, exist_ok=True)
    params, threshold, chosen, arms = select_calibrated_arm(
        targets, data['calibration'], seed, cal)
    write(seed_out / 'calibration-ablation.json', dict(
        selected=dict(optimizer=chosen['optimizer'], margin=chosen['margin']),
        all_arms=arms, steps_per_optimizer=400, total_fitting_steps=400 * len(OPTIMIZER_ARMS)))
    # This file has no runtime schema and cannot be selected in Embedded.
    frozen = dict(generator=VERSION, seed=seed, fixtures_sha256=digest, threshold=threshold,
                  parameters={key: value.tolist() for key, value in params.items()})
    checkpoint = write(seed_out / 'research.json', frozen)
    result, probes = evaluate(data['test'], forward(params, test_batch), threshold)
    checks = gates(result, probes, threshold, available_by_lens)
    checks['cross_calibration_safety'] = (
        all(r['test']['unsupported'] == 0 for r in chosen['cross_calibration'])
        and chosen['full_calibration']['test']['unsupported'] == 0)
    conditional = {}
    for lens, useful in zip(LENSES, result['useful'], strict=True):
        available = available_by_lens[lens]
        conditional[lens] = dict(useful=useful, available=available,
                                 recall=useful / available if available else None)
    with_admission(conditional, admission)
    report = dict(generator=VERSION, seed=seed, partitions=PARTITIONS, fixtures_sha256=digest,
                  research_sha256=checkpoint, threshold=threshold, test=result,
                  ambiguous_training_positives=ambiguous,
                  training_cases_with_proposals=sum(bool(c['examples']) for c in data['train']),
                  training_examples={f'{lens}_{ok}': n for (lens, ok), n in sorted(counts.items())},
                  conditional_test_selection=conditional, checks=checks, qualified=False,
                  selected_calibration_arm=dict(optimizer=chosen['optimizer'], margin=chosen['margin']),
                  calibration_cross=chosen['cross_calibration'],
                  calibration_full=chosen['full_calibration'])
    if all(checks.values()):
        artifact = dict(schema='profile-bottom-k-v2', sample_rows=256, fixtures_sha256=digest,
                        training_cases=len(data['train']), held_out_cases=len(data['test']),
                        useful=result['useful'], unsupported=result['unsupported'],
                        available=result['available'], threshold=threshold[0],
                        link_threshold=threshold[1], probes=probes)
        for key in ('columns', 'pairs', 'hidden', 'scorer'):
            artifact[key] = dict(weights=params[key].T.tolist(), bias=params[key + '_bias'].tolist())
        pending = seed_out / 'validating.json'
        try:
            candidate = write(pending, artifact)
            replay = subprocess.run([trainer, 'validate-sampled-policy', '--input', pending,
                                     '--replay', path], capture_output=True, text=True)
            (seed_out / 'native-replay.txt').write_text(replay.stdout + replay.stderr)
            report['checks']['native_replay'] = replay.returncode == 0
            if replay.returncode == 0:
                pending.rename(seed_out / 'candidate.json')
                report.update(qualified=True, candidate_sha256=candidate)
        finally:
            pending.unlink(missing_ok=True)
    return report


def summarize_seed_runs(seed_runs):
    useful_totals = [sum(run['test']['useful']) for run in seed_runs]
    unsupported_totals = [run['test']['unsupported'] for run in seed_runs]
    return dict(
        useful_min=min(useful_totals),
        useful_median=statistics.median(useful_totals),
        useful_max=max(useful_totals),
        unsupported_max=max(unsupported_totals),
        qualified_count=sum(1 for run in seed_runs if run['qualified']),
    )


def admission_context(path, digest, available_by_lens):
    if path is None:
        return None
    receipt = json.loads(path.read_text())
    if (receipt['schema'] != 'synthetic-sampled-admission-v1'
            or receipt['fixtures_sha256'] != digest or receipt['partitions'] != PARTITIONS):
        raise ValueError('admission report does not match corpus')
    result = receipt['denominators']['test']
    for lens in LENSES:
        r = result[lens]
        oracle = r['oracle_opportunities']
        encoded = r['matching_encoded_proposals']
        verified = r['matching_verified_proposals']
        if not (0 <= verified <= encoded <= oracle and verified == available_by_lens[lens]):
            raise ValueError(f'admission denominator mismatch: {lens}')
    return result


def with_admission(conditional, admission):
    if admission is None:
        return
    for lens in LENSES:
        row = conditional[lens]
        oracle = admission[lens]['oracle_opportunities']
        encoded = admission[lens]['matching_encoded_proposals']
        verified = admission[lens]['matching_verified_proposals']
        row.update(oracle_opportunities=oracle, matching_encoded_proposals=encoded,
                   matching_verified_proposals=verified,
                   missing_admitted_roles=oracle-encoded,
                   matching_roles_not_verified=encoded-verified,
                   matched_verified_but_not_selected=verified-row['useful'],
                   end_to_end_oracle_recall=row['useful']/oracle if oracle else None)


def train(path, out, trainer, *, seeds=FROZEN_SEEDS, admission_report=None):
    seeds = tuple(seeds)
    if not seeds or len(set(seeds)) != len(seeds):
        raise ValueError('seeds must be a non-empty sequence of unique integers')
    data, digest = read(path)
    out.mkdir(parents=True, exist_ok=False)
    targets, ambiguous = training_targets(data['train'])
    counts = Counter((item['input']['fields']['lens'], item['useful'])
                     for row in targets for item in row['examples'])
    cal = batch(data['calibration'])
    test_batch = batch(data['test'])
    available_by_lens = Counter(e['input']['fields']['lens'] for case in data['test']
                                for e in case['examples'] if e['useful'])
    admission = admission_context(admission_report, digest, available_by_lens)

    if len(seeds) == 1:
        seed = seeds[0]
        report = fit_one_seed(
            path, out, trainer, data, digest, targets, ambiguous, counts,
            cal, test_batch, available_by_lens, seed, admission,
        )
        seed_run = dict(
            seed=seed,
            research_sha256=report['research_sha256'],
            candidate_sha256=report.get('candidate_sha256'),
            threshold=report['threshold'],
            test=report['test'],
            conditional_test_selection=report['conditional_test_selection'],
            selected_calibration_arm=report['selected_calibration_arm'],
            checks=report['checks'],
            qualified=report['qualified'],
        )
        report.update(
            seeds=list(seeds),
            seed_count=1,
            primary_seed=seed,
            qualified_seeds=[seed] if report['qualified'] else [],
            all_seeds_qualified=report['qualified'],
            seed_summary=summarize_seed_runs([seed_run]),
            seed_runs=[seed_run],
        )
        # A one-seed smoke may show a locally qualifying fit, but is not the
        # frozen-seed promotion screen. Retain its receipt, not a promotable root.
        report['frozen_seeds_qualified'] = False
        candidate = out / 'candidate.json'
        if candidate.exists():
            candidate.rename(out / 'validated-smoke-candidate.json')
        report.pop('candidate_sha256', None)
        report['qualified'] = False
        write(out / 'qualification.json', report)
        print(json.dumps(report))
        return report

    seed_reports = []
    seed_runs = []
    for seed in seeds:
        seed_dir = out / f'seed-{seed}'
        seed_report = fit_one_seed(
            path, seed_dir, trainer, data, digest, targets, ambiguous, counts,
            cal, test_batch, available_by_lens, seed, admission,
        )
        write(seed_dir / 'qualification.json', seed_report)
        seed_reports.append((seed, seed_dir, seed_report))
        seed_runs.append(dict(
            seed=seed,
            research_sha256=seed_report['research_sha256'],
            candidate_sha256=seed_report.get('candidate_sha256'),
            threshold=seed_report['threshold'],
            test=seed_report['test'],
            conditional_test_selection=seed_report['conditional_test_selection'],
            selected_calibration_arm=seed_report['selected_calibration_arm'],
            checks=seed_report['checks'],
            qualified=seed_report['qualified'],
        ))

    # Do not pick a seed after looking at the held-out labels. The frozen
    # protocol fixes the primary to 42; explicit custom seeds remain research.
    primary_seed, primary_dir, primary_report = next(
        (item for item in seed_reports if item[0] == FROZEN_SEEDS[0]),
        seed_reports[0],
    )
    shutil.copyfile(primary_dir / 'research.json', out / 'research.json')
    shutil.copyfile(primary_dir / 'calibration-ablation.json', out / 'calibration-ablation.json')
    qualified_seeds = [run['seed'] for run in seed_runs if run['qualified']]
    frozen_seeds_qualified = (
        admission is not None
        and set(seeds) == set(FROZEN_SEEDS)
        and len(qualified_seeds) == len(FROZEN_SEEDS)
    )
    if frozen_seeds_qualified and primary_report['qualified']:
        shutil.copyfile(primary_dir / 'candidate.json', out / 'candidate.json')
    sealed_panel = None
    if frozen_seeds_qualified and (out / 'candidate.json').exists():
        from sealed_panel_report import evaluate_sealed_panel
        sealed_report = evaluate_sealed_panel(
            trainer, out / 'candidate.json', out, workers=4,
        )
        sealed_panel = dict(
            schema=sealed_report['schema'],
            report_file='sealed-panel-comparison.json',
            episodes_file=sealed_report['episodes_file'],
            episodes_sha256=sealed_report['episodes_sha256'],
            unseen_cases=sealed_report['unseen_cases'],
            ineligible_cases=sealed_report['ineligible_cases'],
            k1_unsupported=sealed_report['k1']['unsupported'],
            k3_unsupported=sealed_report['k3']['unsupported'],
            ineligible_all_abstained=(
                sealed_report['ineligible_controls']['k1']['all_abstained']
                and sealed_report['ineligible_controls']['k3']['all_abstained']
            ),
        )
    report = dict(
        primary_report,
        seeds=list(seeds),
        seed_count=len(seeds),
        primary_seed=primary_seed,
        qualified_seeds=qualified_seeds,
        all_seeds_qualified=len(qualified_seeds) == len(seeds),
        frozen_seeds_qualified=frozen_seeds_qualified,
        qualified=frozen_seeds_qualified,
        seed_summary=summarize_seed_runs(seed_runs),
        seed_runs=seed_runs,
    )
    if sealed_panel is not None:
        report['sealed_panel'] = sealed_panel
    if not frozen_seeds_qualified:
        # Keep diagnostics without exporting a root candidate when any gate is missing.
        report.pop('candidate_sha256', None)
    write(out / 'qualification.json', report)
    print(json.dumps(report))
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', type=Path, required=True)
    parser.add_argument('--cases', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--admission-report', type=Path,
                        help='Exact-corpus admission receipt required to export a qualified root candidate')
    parser.add_argument(
        '--seeds',
        default=','.join(str(seed) for seed in FROZEN_SEEDS),
        help='comma-separated predeclared training seeds (defaults to 5 frozen seeds)',
    )
    parser.add_argument(
        '--single-seed',
        action='store_true',
        help='run only the primary frozen seed (42) for fast smoke checks',
    )
    args = parser.parse_args()
    selected_seeds = (FROZEN_SEEDS[0],) if args.single_seed else parse_seeds(args.seeds)
    train(args.cases, args.out, args.trainer, seeds=selected_seeds,
          admission_report=args.admission_report)
