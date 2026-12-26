"""Reproducible sealed unseen-domain K=1 vs K<=3 comparison and episode receipts.

Evaluates a frozen, already-qualified sampled candidate on a disjoint sealed
synthetic panel (unseen domain vocabularies outside scenarios.py 0..99,999 plus
deliberately ineligible negative controls) using Rust `bbk-trainer
compare-sampled-fields`. Scores equivalent-column (derived affine measure) cases
separately from non-equivalent cases and writes downloadable per-episode JSONL
receipts. Offline synthetic evidence only; does not exercise the separate
Embedded deterministic rule-exploration fallback.
"""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from datetime import date, timedelta
import hashlib
import json
from pathlib import Path
import random
import subprocess

import encode_policy as ep
import scenarios as sc
import truth

SEALED_SCHEMA = 'synthetic-sealed-panel-comparison-v1'
SEALED_SALT = 'studio-synthetic-v1-sealed-unseen-2026-12-26'
UNSEEN_DOMAINS = (
    ('aviation', 'flown_at', 'hub', 'fuel_liters', 'aircraft'),
    ('healthcare', 'admitted_at', 'ward', 'wait_minutes', 'clinic'),
)
DEFAULT_UNSEEN_CASES = 2_000
DEFAULT_INELIGIBLE_CASES = 40


def sealed_scenario(idx):
    """Build one disjoint unseen-domain scenario aligned to scenarios.py weeks."""
    slot, task = divmod(idx, len(sc.TASKS))
    family, roles, question = sc.TASKS[task]
    domain, when, group, metric, entity = UNSEEN_DOMAINS[
        (slot + 3 * task) % len(UNSEEN_DOMAINS)
    ]
    seed = int.from_bytes(
        hashlib.sha256(f'{SEALED_SALT}/{idx}'.encode()).digest()[:8], 'big'
    )
    rng = random.Random(seed)
    size = sc.SIZES[rng.randrange(len(sc.SIZES))]
    if slot % 100 == 99:
        size = (4096, 4097, 8192)[(slot // 100 + task) % 3]
    size = max(257, min(size, 4097))
    labels = dict(
        time=when, stamp=when, group=group, value=metric, count='units',
        key='record_id', entity=entity, partner='partner_id', code='reference',
        parent='parent_id', target='outcome', flag='eligible', later='closed_at',
    )
    fields = [(r, sc.TYPES[r], labels[r]) for r in roles.split()]
    mask = ((idx + sc.COUNT) * 158003) % (1 << len(sc.CONTEXT))
    selected = [item for bit, item in enumerate(sc.CONTEXT) if mask & (1 << bit)]
    bundle = []
    for item in selected:
        kind = item[1]
        copies = 3 if kind in ('date', 'identifier') else 2 if kind in sc.TYPES.values() else 1
        bundle.extend([item] * copies)
    n = len(bundle)
    if slot % 50 == 49:
        n = sc.MAX_STUDIO_FIELDS - len(fields)
    elif slot % 7 == 6:
        n += len(selected)
    if n and not selected:
        selected = list(sc.CONTEXT)
    copies = {}
    for k in range(n):
        name, kind = (
            bundle[k] if k < len(bundle)
            else selected[(k - len(bundle)) % len(selected)]
        )
        copy = copies.get(name, 0)
        copies[name] = copy + 1
        role = f'{name}_{copy}'
        fields.append((role, kind, role if copy else name))
    naming = rng.randrange(4)
    rng.shuffle(fields)
    if naming == 0:
        fields = [(r, t, f'f{i:03}') for i, (r, t, _) in enumerate(fields)]
    elif naming == 1:
        fields = [(r, t, h.replace('_', ' ').title()) for r, t, h in fields]
    # Monday-aligned ISO week epoch matching scenarios.py.
    epoch = date(2018, 1, 1) + timedelta(weeks=rng.randrange(360))
    return sc.Scenario(
        idx, domain, 'sealed_unseen', family, question, size, seed, tuple(fields),
        rng.randint(8, 380), rng.randint(3, 77), epoch,
        rng.choice(('ordered', 'reverse', 'interleaved')),
    )


def ineligible_table(idx, base_id):
    """Build a deliberately ineligible table (expected abstention in all arms)."""
    kind = idx % 4
    rows = 300
    if kind == 0:
        # Constant numeric & single group, no repeated identifier pairs.
        cols = ['record_id', 'site', 'metric']
        data = [[f'R{i:04d}', 'only_site', '10.00'] for i in range(rows)]
        reason = 'constant_numeric_and_single_group'
    elif kind == 1:
        # Unique unrepeated IDs and free text only.
        cols = ['uid', 'token', 'note']
        data = [[f'U{i:04d}', f'T{i:04d}', f'note-{i % 5}'] for i in range(rows)]
        reason = 'unique_identifiers_only'
    elif kind == 2:
        # Single calendar day (no multi-week comparison) + non-repeating IDs.
        cols = ['event_date', 'bucket', 'amount', 'row_key']
        data = [['2024-03-04', f'B{i % 3}', f'{10 + (i % 7):.2f}', f'K{i:04d}'] for i in range(rows)]
        reason = 'single_period_date'
    else:
        # Sparse/missing values in all measures and single category.
        cols = ['event_date', 'bucket', 'amount']
        data = [[f'2024-03-{4 + (i % 14):02d}', 'S0', ''] for i in range(rows)]
        reason = 'empty_measure_and_single_group'
    return dict(id=base_id + idx, fields=cols, rows=data, control_kind=reason)


def parse_candidate_roles(rec, columns):
    cid = rec['candidate_id']
    if rec['lens'] == 'change_investigation':
        parts = cid.split(':')
        if len(parts) != 4 or parts[0] != 'change':
            return None
        indices = []
        for token in parts[1:]:
            if token[1:] == 'none':
                return None
            indices.append(int(token[1:]))
        return [columns[i] for i in indices]
    return sorted([columns[i] for i in rec['fields']])


def _score_shard(args):
    trainer, candidate, indices = args
    payloads = []
    meta = {}
    for idx in indices:
        case = sealed_scenario(idx)
        rows = list(case.rows())
        payloads.append(json.dumps(
            dict(id=idx, fields=case.columns, rows=[[str(v) for v in row] for row in rows]),
            separators=(',', ':'),
        ))
        facts = truth.answer(case, rows)
        roles = {r: h for r, _, h in case.fields}
        has_equiv_measure = any(kind == 'derived_decimal' for _, kind, _ in case.fields)
        meta[idx] = dict(
            domain=case.domain,
            family=case.family,
            rows=case.size,
            columns=case.columns,
            has_equivalent_measure=has_equiv_measure,
            expected={
                lens: ep.expected_roles(lens, roles, facts)
                for lens in ep.LENSES
            },
        )
    proc = subprocess.run(
        [str(trainer), 'compare-sampled-fields', '--input', str(candidate)],
        input=('\n'.join(payloads) + '\n').encode(),
        capture_output=True,
        check=True,
    )
    episodes = []
    for line in proc.stdout.decode().splitlines():
        res = json.loads(line)
        info = meta[res['id']]
        cols = info['columns']
        expected = info['expected']
        admitted = {'k1': {}, 'k3': {}}
        for lens in ep.LENSES:
            exp = expected[lens]
            if exp is None:
                admitted['k1'][lens] = False
                admitted['k3'][lens] = False
                continue
            admitted['k1'][lens] = any(
                c['primary'] and c['admitted'] and c['lens'] == lens
                and parse_candidate_roles(c, cols) == exp
                for c in res['candidates']
            )
            admitted['k3'][lens] = any(
                c['admitted'] and c['lens'] == lens
                and parse_candidate_roles(c, cols) == exp
                for c in res['candidates']
            )

        def summarize_winner(winner):
            if winner is None:
                return dict(decision='abstain', lens=None, candidate_id=None,
                            verified=False, useful=False, unsupported=False)
            lens = winner['lens']
            exp = expected[lens]
            ok = bool(winner.get('verified', False)) and exp is not None and (
                parse_candidate_roles(winner, cols) == exp
            )
            return dict(
                decision=lens,
                lens=lens,
                candidate_id=winner['candidate_id'],
                verified=bool(winner.get('verified', False)),
                useful=ok,
                unsupported=not ok,
                score=winner.get('score'),
            )

        episodes.append(dict(
            id=res['id'],
            panel='sealed_unseen',
            domain=info['domain'],
            family=info['family'],
            rows=info['rows'],
            has_equivalent_measure=info['has_equivalent_measure'],
            oracle={lens: expected[lens] is not None for lens in ep.LENSES},
            admitted=admitted,
            k1=summarize_winner(res['primary']),
            k3=summarize_winner(res['expanded']),
        ))
    return episodes


def _score_ineligible(trainer, candidate, count, base_id):
    tables = [ineligible_table(i, base_id) for i in range(count)]
    payload = '\n'.join(
        json.dumps(dict(id=t['id'], fields=t['fields'], rows=t['rows']), separators=(',', ':'))
        for t in tables
    ) + '\n'
    proc = subprocess.run(
        [str(trainer), 'compare-sampled-fields', '--input', str(candidate)],
        input=payload.encode(),
        capture_output=True,
        check=True,
    )
    by_id = {t['id']: t for t in tables}
    episodes = []
    for line in proc.stdout.decode().splitlines():
        res = json.loads(line)
        t = by_id[res['id']]
        def arm_view(w):
            if w is None:
                return dict(decision='abstain', lens=None, candidate_id=None,
                            verified=False, useful=False, unsupported=False)
            return dict(decision=w['lens'], lens=w['lens'], candidate_id=w['candidate_id'],
                        verified=bool(w.get('verified', False)), useful=False, unsupported=True)
        episodes.append(dict(
            id=res['id'],
            panel='ineligible_control',
            domain='ineligible',
            family=t['control_kind'],
            rows=len(t['rows']),
            has_equivalent_measure=False,
            oracle={lens: False for lens in ep.LENSES},
            admitted={'k1': {lens: False for lens in ep.LENSES},
                      'k3': {lens: False for lens in ep.LENSES}},
            k1=arm_view(res['primary']),
            k3=arm_view(res['expanded']),
        ))
    return episodes


def _aggregate(episodes, arm):
    counts = Counter()
    by_lens = {lens: Counter() for lens in ep.LENSES}
    equiv_chg = {'equivalent_measure': Counter(), 'non_equivalent_measure': Counter()}
    for row in episodes:
        w = row[arm]
        counts['cases'] += 1
        counts['abstained'] += int(w['decision'] == 'abstain')
        counts['useful'] += int(w['useful'])
        counts['unsupported'] += int(w['unsupported'])
        for lens in ep.LENSES:
            if row['oracle'][lens]:
                by_lens[lens]['oracle_opportunities'] += 1
            if row['admitted'][arm][lens]:
                by_lens[lens]['admitted_proposals'] += 1
            if w['useful'] and w['lens'] == lens:
                by_lens[lens]['selected_verified'] += 1
        if row['oracle']['change_investigation']:
            bucket = equiv_chg[
                'equivalent_measure' if row['has_equivalent_measure'] else 'non_equivalent_measure'
            ]
            bucket['oracle_opportunities'] += 1
            bucket['admitted_proposals'] += int(row['admitted'][arm]['change_investigation'])
            bucket['selected_verified'] += int(w['useful'] and w['lens'] == 'change_investigation')

    def rates(c):
        oracle = c['oracle_opportunities']
        admitted = c['admitted_proposals']
        selected = c['selected_verified']
        return dict(
            oracle_opportunities=oracle,
            admitted_proposals=admitted,
            selected_verified=selected,
            admission_rate=admitted / oracle if oracle else None,
            conditional_coverage=selected / admitted if admitted else None,
            end_to_end_oracle_recall=selected / oracle if oracle else None,
        )

    return dict(
        cases=counts['cases'],
        useful=counts['useful'],
        unsupported=counts['unsupported'],
        abstained=counts['abstained'],
        by_lens={lens: rates(by_lens[lens]) for lens in ep.LENSES},
        change_investigation_equivalent_split={
            key: rates(val) for key, val in equiv_chg.items()
        },
    )


def evaluate_sealed_panel(trainer, candidate, out_dir, *, unseen_count=DEFAULT_UNSEEN_CASES,
                          ineligible_count=DEFAULT_INELIGIBLE_CASES, workers=4):
    """Run sealed K=1 vs K<=3 comparison and write downloadable JSON + JSONL receipts."""
    out_dir.mkdir(parents=True, exist_ok=True)
    candidate_sha = hashlib.sha256(candidate.read_bytes()).hexdigest()
    shards = [
        (trainer, candidate, list(range(i, min(unseen_count, i + 100))))
        for i in range(0, unseen_count, 100)
    ]
    unseen_episodes = []
    if workers > 1 and len(shards) > 1:
        with ProcessPoolExecutor(min(workers, len(shards))) as pool:
            for chunk in pool.map(_score_shard, shards):
                unseen_episodes.extend(chunk)
    else:
        for shard in shards:
            unseen_episodes.extend(_score_shard(shard))
    ineligible_episodes = _score_ineligible(trainer, candidate, ineligible_count, unseen_count)
    all_episodes = unseen_episodes + ineligible_episodes

    episodes_path = out_dir / 'sealed-panel-episodes.jsonl'
    digest = hashlib.sha256()
    with episodes_path.open('wb') as stream:
        for row in all_episodes:
            encoded = (json.dumps(row, separators=(',', ':'), allow_nan=False) + '\n').encode()
            stream.write(encoded)
            digest.update(encoded)
    episodes_sha = digest.hexdigest()

    by_domain = {}
    for domain in sorted({r['domain'] for r in unseen_episodes}):
        sub = [r for r in unseen_episodes if r['domain'] == domain]
        by_domain[domain] = {
            'k1': _aggregate(sub, 'k1'),
            'k3': _aggregate(sub, 'k3'),
        }

    ineligible_summary = {
        arm: dict(
            cases=len(ineligible_episodes),
            abstained=sum(r[arm]['decision'] == 'abstain' for r in ineligible_episodes),
            unsupported=sum(r[arm]['unsupported'] for r in ineligible_episodes),
            all_abstained=all(r[arm]['decision'] == 'abstain' for r in ineligible_episodes),
        )
        for arm in ('k1', 'k3')
    }

    report = dict(
        schema=SEALED_SCHEMA,
        salt=SEALED_SALT,
        domains=[d[0] for d in UNSEEN_DOMAINS],
        unseen_cases=len(unseen_episodes),
        ineligible_cases=len(ineligible_episodes),
        candidate_sha256=candidate_sha,
        episodes_file=episodes_path.name,
        episodes_sha256=episodes_sha,
        scope=(
            'Offline synthetic unseen-domain sealed panel scored by Rust '
            'bbk-trainer compare-sampled-fields (BASELINE_K1 vs BOUNDED_K3). '
            'Abstentions reflect sampled policy abstention only and do not '
            'invoke the separate Embedded deterministic rule-exploration fallback.'
        ),
        k1=_aggregate(unseen_episodes, 'k1'),
        k3=_aggregate(unseen_episodes, 'k3'),
        by_domain=by_domain,
        ineligible_controls=ineligible_summary,
    )
    report_path = out_dir / 'sealed-panel-comparison.json'
    report_path.write_text(json.dumps(report, indent=2, allow_nan=False) + '\n', encoding='utf-8')
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', type=Path, required=True)
    parser.add_argument('--candidate', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--unseen-count', type=int, default=DEFAULT_UNSEEN_CASES)
    parser.add_argument('--ineligible-count', type=int, default=DEFAULT_INELIGIBLE_CASES)
    parser.add_argument('--workers', type=int, default=4)
    args = parser.parse_args()
    rep = evaluate_sealed_panel(
        args.trainer, args.candidate, args.out,
        unseen_count=args.unseen_count,
        ineligible_count=args.ineligible_count,
        workers=args.workers,
    )
    print(json.dumps(rep, indent=2))
