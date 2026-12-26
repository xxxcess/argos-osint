"""Reproducible sealed unseen-domain K=1 vs K<=3 comparison and episode receipts.

Evaluates a frozen, already-qualified sampled candidate on a disjoint sealed
synthetic panel (unseen domain vocabularies outside scenarios.py 0..99,999 plus
deliberately ineligible negative controls) using Rust `bbk-trainer
compare-sampled-fields`. Scores equivalent-column (derived affine measure) cases
separately from non-equivalent cases and writes downloadable per-episode JSONL
receipts. Replay the Embedded selector separately from the sampled-only decisions.
Offline synthetic evidence only.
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

SEALED_SCHEMA = 'synthetic-sealed-panel-comparison-v2'
SEALED_SALT = 'studio-synthetic-v1-sealed-unseen-2026-12-26'
UNSEEN_DOMAINS = (
    ('aviation', 'flown_at', 'hub', 'fuel_liters', 'aircraft'),
    ('healthcare', 'admitted_at', 'ward', 'wait_minutes', 'clinic'),
)
DEFAULT_UNSEEN_CASES = 2_000
DEFAULT_INELIGIBLE_CASES = 40
ARMS = ('k1', 'k3', 'k3_link_floor')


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


def lens_winners(candidates, primary_only):
    """Freeze each lens independently before any verification or oracle lookup."""
    winners = dict.fromkeys(ep.LENSES)
    for c in candidates:
        if (primary_only and not c['primary']) or c['score'] is None:
            continue
        best = winners[c['lens']]
        if best is None or c['score'] > best['score']:
            winners[c['lens']] = c
    return winners


def _decisions(res, columns, expected):
    by_lens = {arm: lens_winners(res['candidates'], arm == 'k1') for arm in ('k1', 'k3')}
    # Protect the exact sampled K1 Link decision even when verification fails.
    # Replacing only bad choices would leak downstream evidence into selection.
    k1, k3 = res['primary'], res['expanded']
    protected = k1 if k1 and k1['lens'] == 'entity_link_review' else k3

    def matches(c):
        exp = expected[c['lens']]
        return exp is not None and parse_candidate_roles(c, columns) == exp

    def grade(c):
        if c is None:
            return dict(decision='abstain', lens=None, candidate_id=None,
                        verified=False, useful=False, unsupported=False)
        useful = c['verified'] and matches(c)
        return dict(decision=c['lens'], lens=c['lens'], candidate_id=c['candidate_id'],
                    verified=c['verified'], useful=useful, unsupported=not useful,
                    score=c.get('score'))

    admitted = {}
    before_arbitration = {}
    for arm, winners in by_lens.items():
        admitted[arm] = {}
        before_arbitration[arm] = {}
        for lens, winner in winners.items():
            plans = [c for c in res['candidates'] if c['lens'] == lens and c['admitted']
                     and (arm == 'k3' or c['primary'])]
            admitted[arm][lens] = any(map(matches, plans))
            before_arbitration[arm][lens] = dict(
                plans=len(plans), verified=sum(c['verified'] for c in plans),
                verified_on_task=any(c['verified'] and matches(c) for c in plans),
                winner=grade(winner),
            )

    embedded = {}
    for arm, selected in res['embedded'].items():
        if selected is None:
            embedded[arm] = dict(producer='none', lens=None, outcome='abstain')
        else:
            if selected['lens'] in ep.LENSES:
                chosen = selected if selected['producer'] == 'deterministic_rule' else res[
                    'primary' if arm == 'k1' else 'expanded']
                outcome = 'useful' if grade(chosen)['useful'] else 'unsupported'
            else:
                outcome = 'ungraded_other_lens'
            embedded[arm] = dict(producer=selected['producer'], lens=selected['lens'],
                                 candidate_id=selected['candidate_id'], outcome=outcome)
    return dict(
        oracle={lens: expected[lens] is not None for lens in ep.LENSES},
        admitted=admitted, before_arbitration=before_arbitration, embedded=embedded,
        k1=grade(k1), k3=grade(k3), k3_link_floor=grade(protected),
    )


def _replay(trainer, candidate, payloads, ids):
    proc = subprocess.run(
        [str(trainer), 'compare-sampled-fields', '--audit-selection', '--input', str(candidate)],
        input='\n'.join(payloads) + '\n', text=True, capture_output=True,
    )
    if proc.returncode:
        raise ValueError(f'field audit failed: {proc.stderr}')
    results = [json.loads(line) for line in proc.stdout.splitlines()]
    if [row['id'] for row in results] != list(ids):
        raise ValueError('missing, duplicate or misaligned audit result')
    return results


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
    episodes = []
    for res in _replay(trainer, candidate, payloads, indices):
        info = meta[res['id']]
        episodes.append(dict(
            id=res['id'],
            panel='sealed_unseen',
            domain=info['domain'],
            family=info['family'],
            rows=info['rows'],
            has_equivalent_measure=info['has_equivalent_measure'],
            **_decisions(res, info['columns'], info['expected']),
        ))
    return episodes


def _score_ineligible(trainer, candidate, count, base_id):
    tables = [ineligible_table(i, base_id) for i in range(count)]
    payloads = [json.dumps(dict(id=t['id'], fields=t['fields'], rows=t['rows']),
                           separators=(',', ':')) for t in tables]
    episodes = []
    results = _replay(trainer, candidate, payloads, range(base_id, base_id + count))
    for t, res in zip(tables, results, strict=True):
        episodes.append(dict(
            id=res['id'],
            panel='ineligible_control',
            domain='ineligible',
            family=t['control_kind'],
            rows=len(t['rows']),
            has_equivalent_measure=False,
            **_decisions(res, t['fields'], dict.fromkeys(ep.LENSES)),
        ))
    return episodes


def _aggregate(episodes, arm):
    budget = 'k1' if arm == 'k1' else 'k3'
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
            if row['admitted'][budget][lens]:
                by_lens[lens]['admitted_proposals'] += 1
            pre = row['before_arbitration'][budget][lens]
            for key in ('plans', 'verified', 'verified_on_task'):
                by_lens[lens][key] += pre[key]
            by_lens[lens]['useful_before_arbitration'] += pre['winner']['useful']
            by_lens[lens]['unsupported_before_arbitration'] += pre['winner']['unsupported']
            if w['useful'] and w['lens'] == lens:
                by_lens[lens]['selected_verified'] += 1
        if row['oracle']['change_investigation']:
            bucket = equiv_chg[
                'equivalent_measure' if row['has_equivalent_measure'] else 'non_equivalent_measure'
            ]
            bucket['oracle_opportunities'] += 1
            bucket['admitted_proposals'] += int(row['admitted'][budget]['change_investigation'])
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
        by_lens={lens: {**by_lens[lens], **rates(by_lens[lens])} for lens in ep.LENSES},
        change_investigation_equivalent_split={
            key: rates(val) for key, val in equiv_chg.items()
        },
    )


def _embedded_summary(episodes):
    result = {}
    for arm in ('k1', 'k3'):
        rows = [row['embedded'][arm] for row in episodes]
        rules = [r for r in rows if r['producer'] == 'deterministic_rule']
        result[arm] = dict(
            cases=len(rows), producers=dict(Counter(r['producer'] for r in rows)),
            outcomes=dict(Counter(r['outcome'] for r in rows)),
            fallback_lenses=dict(Counter(r['lens'] for r in rules)),
            fallback_outcomes=dict(Counter(r['outcome'] for r in rules)),
        )
    return result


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
        by_domain[domain] = {arm: _aggregate(sub, arm) for arm in ARMS}

    ineligible_summary = {
        arm: dict(
            cases=len(ineligible_episodes),
            abstained=sum(r[arm]['decision'] == 'abstain' for r in ineligible_episodes),
            unsupported=sum(r[arm]['unsupported'] for r in ineligible_episodes),
            all_abstained=all(r[arm]['decision'] == 'abstain' for r in ineligible_episodes),
        )
        for arm in ARMS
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
            'k3_link_floor keeps each K1 Entity Link winner before verification. '
            'Embedded separately replays both unmodified selectors including rules. '
            'Only Change and Link have labels. Other lenses are ungraded.'
        ),
        **{arm: _aggregate(unseen_episodes, arm) for arm in ARMS},
        embedded=dict(sealed_unseen=_embedded_summary(unseen_episodes),
                      ineligible_controls=_embedded_summary(ineligible_episodes)),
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
