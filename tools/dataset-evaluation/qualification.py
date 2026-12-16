"""Score a sealed sampled Dataset Studio panel with independently adjudicated results."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import random
import re

from evaluate import unique


PROTOCOL = Path(__file__).with_name('qualification-v2') / 'manifest.json'
PRODUCERS = {'neural', 'rule', 'verified_findings'}


def read(path):
    data = path.read_bytes()
    return json.loads(data, object_pairs_hook=unique), hashlib.sha256(data).hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def nonempty(value):
    return isinstance(value, str) and bool(value.strip())


def sha256(value):
    return isinstance(value, str) and re.fullmatch(r'[a-f0-9]{64}', value) is not None


def action(record):
    lens, fields = record['lens'], record['fields']
    require(nonempty(lens) and isinstance(fields, list) and all(map(nonempty, fields))
            and len(set(fields)) == len(fields), 'invalid action identity')
    return lens, tuple(fields)


def by_id(entries):
    result = {entry['id']: entry for entry in entries}
    require(len(result) == len(entries) and all(map(nonempty, result)),
            'case IDs must be unique and nonempty')
    return result


def ratio(items, numerator, denominator, protocol):
    groups = defaultdict(lambda: [0, 0])
    for item in items:
        if denominator(item):
            counts = groups[item['cluster']]
            counts[0] += numerator(item)
            counts[1] += 1
    values = list(groups.values())
    n = sum(total for _, total in values)
    hits = sum(passed for passed, _ in values)
    interval = None
    if len(values) >= 2 and 0 < hits < n:
        # Resample entire dependency clusters, including when a cluster spans families.
        rng = random.Random(protocol['bootstrap_seed'])
        estimates = []
        for _ in range(protocol['bootstrap_resamples']):
            draw = rng.choices(values, k=len(values))
            estimates.append(sum(x[0] for x in draw) / sum(x[1] for x in draw))
        estimates.sort()
        interval = [estimates[int(p * (len(estimates) - 1))] for p in (0.025, 0.975)]
    report = dict(hits=hits, total=n, rate=hits / n if n else None,
                  clusters=len(values), clustered_interval_95=interval)
    if len(values) >= 2 and hits in (0, n):
        # With unanimous results report a bound on the independent cluster endpoint.
        endpoint = 0.025 ** (1 / len(values))
        report['unanimous_cluster_bound_95'] = [endpoint, 1] if hits else [0, 1 - endpoint]
    return report


def reopened(publication, case):
    # Missing receipts from older runs remain visible as failed reopens.
    receipt = publication.get('restart')
    if receipt is None:
        return False
    require(isinstance(receipt, dict), 'invalid restart receipt')
    return (nonempty(publication.get('result_id'))
            and sha256(publication.get('result_sha256'))
            and receipt.get('result_id') == publication['result_id']
            and receipt.get('result_sha256') == publication['result_sha256']
            and receipt.get('input_sha256') == case['input_sha256']
            and nonempty(receipt.get('before_session'))
            and nonempty(receipt.get('after_session'))
            and receipt['before_session'] != receipt['after_session'])


def adjudicate(case, observation, protocol):
    mode, kind, lens = case['mode'], case['label'], case['lens']
    require(mode in protocol['modes'], 'invalid evaluation mode')
    require(kind in ('supported', 'correct_abstention', 'unsupported_product', 'ambiguous'),
            'invalid label')
    require(nonempty(case['family']) and nonempty(case['cluster']), 'missing family or cluster')
    require(case['partition'] == 'sealed_test', 'case is not assigned to sealed test')
    transformations = case['transformations']
    require(isinstance(transformations, list)
            and (mode == 'autonomous' and not transformations
                 or mode == 'assisted' and transformations and all(map(nonempty, transformations))),
            'scope modifications must be disclosed in assisted mode')
    choices = set(map(action, case['acceptable_neural']))
    products = set(map(action, case['acceptable_products']))
    supported = kind == 'supported'
    require((supported and lens in protocol['lenses'] and choices
             and all(choice[0] == lens for choice in choices))
            or (not supported and lens is None and not choices), 'invalid supported-task labels')

    candidates = set(map(action, observation['admitted']))
    require(all(candidate[0] in protocol['lenses'] for candidate in candidates),
            'unknown admitted lens')
    selection = observation['selection']
    producer = selection['producer'] if selection else None
    require(selection is None or bool(selection) and producer in PRODUCERS,
            'unknown selection producer')
    selected = action(selection) if selection else None
    is_neural = producer == 'neural'
    require(not is_neural or selected in candidates, 'neural selection was not admitted')
    verified = selection['verified'] if selection else None
    require(verified is None or type(verified) is bool, 'invalid selection verification')
    selected_correctly = is_neural and selected in choices
    publications = observation['publications']
    valid_publications = []
    result_ids, evidence_digests = set(), set()
    duplicates = 0
    for publication in publications:
        publication_producer = publication['producer']
        require(type(publication['oracle_passed']) is bool
                and type(publication['verified']) is bool
                and publication_producer in PRODUCERS, 'invalid publication receipt')
        published_action = action(publication)
        result_id, digest = publication.get('result_id'), publication.get('result_sha256')
        duplicate = False
        if nonempty(result_id):
            duplicate = result_id in result_ids
            result_ids.add(result_id)
        if sha256(digest):
            evidence = publication_producer, published_action, digest
            duplicate = duplicate or evidence in evidence_digests
            evidence_digests.add(evidence)
        duplicates += duplicate

        if publication_producer == 'neural':
            allowed = selected_correctly and verified is True and published_action == selected
        else:
            allowed = published_action in choices or published_action in products
        if allowed and publication['oracle_passed'] and publication['verified']:
            valid_publications.append(publication)
    neural_publication = any(p['producer'] == 'neural' for p in valid_publications)
    recovered = [p for p in valid_publications if reopened(p, case)]
    restored = len(recovered)
    neural_recovered = any(p['producer'] == 'neural' for p in recovered)
    failure = None
    if supported:
        if not candidates:
            failure = 'no_candidates'
        elif not choices & candidates:
            failure = 'missing_configuration'
        elif not selected_correctly:
            failure = 'selection'
        elif verified is not True:
            failure = 'verification'
        elif not neural_publication:
            failure = 'publication'
        elif restored != len(valid_publications):
            failure = 'restart'
    negative = kind in ('correct_abstention', 'unsupported_product')
    unsupported_selection = negative and (is_neural or (
        selected is not None and selected not in products))
    return dict(
        mode=mode, lens=lens, family=case['family'], cluster=case['cluster'],
        supported=supported, admitted=bool(choices & candidates),
        selected=selected_correctly, published=bool(valid_publications),
        neural_published=neural_publication, neural_recovered=neural_recovered, restored=restored,
        valid_publications=len(valid_publications), failure=failure,
        negative=negative, correct_abstention=negative and not unsupported_selection,
        neural=is_neural, verified=verified, producer=producer,
        unsupported_selection=unsupported_selection,
        unsupported_publications=len(publications) - len(valid_publications),
        duplicate_publications=duplicates,
        publications=len(publications),
        fallback_publications=sum(p['producer'] != 'neural' for p in valid_publications),
    )


def lens_metrics(items, protocol):
    return dict(
        admission_recall=ratio(items, lambda x: x['admitted'], lambda x: True, protocol),
        conditional_selection_recall=ratio(items, lambda x: x['selected'],
                                           lambda x: x['admitted'], protocol),
        verified_neural_yield=ratio(items, lambda x: x['neural_published'],
                                    lambda x: True, protocol),
        restart_recall=ratio(items, lambda x: x['restored'] == x['valid_publications'],
                             lambda x: x['published'], protocol),
        first_failure=dict(Counter(x['failure'] for x in items if x['failure'])),
        end_to_end_yield=ratio(items, lambda x: x['published'], lambda x: True, protocol),
        recovered_product_yield=ratio(items, lambda x: x['restored'] > 0, lambda x: True, protocol),
        recovered_neural_yield=ratio(items, lambda x: x['neural_recovered'], lambda x: True, protocol),
    )


def report_mode(items, protocol):
    def over(result, threshold, cases, clusters):
        return (result['total'] >= cases and result['clusters'] >= clusters
                and result['rate'] is not None and result['rate'] >= threshold)

    lenses = {}
    for lens in protocol['lenses']:
        positive = [x for x in items if x['lens'] == lens]
        metrics = lens_metrics(positive, protocol)
        families = {
            family: lens_metrics([x for x in positive if x['family'] == family], protocol)
            for family in sorted({x['family'] for x in positive})
        }
        qualifying_families = sum(over(
            row['admission_recall'], protocol['minimum_family_admission_recall'],
            protocol['minimum_positive_cases_per_family'],
            protocol['minimum_positive_clusters_per_family'],
        ) for row in families.values())
        metrics['families'] = families
        metrics['qualified'] = (
            over(metrics['admission_recall'], protocol['minimum_admission_recall'],
                 protocol['minimum_positive_cases_per_lens'],
                 protocol['minimum_positive_clusters_per_lens'])
            and over(metrics['conditional_selection_recall'],
                     protocol['minimum_conditional_selection_recall'],
                     protocol['minimum_admitted_cases_per_lens'],
                     protocol['minimum_positive_clusters_per_lens'])
            and over(metrics['verified_neural_yield'], protocol['minimum_verified_neural_yield'],
                     protocol['minimum_positive_cases_per_lens'],
                     protocol['minimum_positive_clusters_per_lens'])
            and over(metrics['restart_recall'], protocol['minimum_restart_recall'], 1, 1)
            and qualifying_families >= protocol['minimum_positive_families_per_lens']
            and qualifying_families == len(families)
        )
        lenses[lens] = metrics

    negative = [x for x in items if x['negative']]
    labeled = [x for x in items if x['negative'] or x['supported']]
    unsupported = sum(x['unsupported_selection'] for x in negative)
    bad_publications = sum(x['unsupported_publications'] for x in items)
    duplicates = sum(x['duplicate_publications'] for x in items)
    failed_reopens = sum(x['valid_publications'] - x['restored'] for x in items)
    negative_families = len({x['family'] for x in negative})
    return dict(
        qualified=(all(x['qualified'] for x in lenses.values()) and not unsupported
                   and not bad_publications and not duplicates and not failed_reopens
                   and negative_families >= protocol['minimum_negative_families']),
        lenses=lenses, cases=len(items), negative_families=negative_families,
        unsupported_selections=unsupported, unsupported_publications=bad_publications,
        duplicate_publications=duplicates,
        failed_reopens=failed_reopens,
        selection_sources=dict(Counter(x['producer'] or 'abstain' for x in items)),
        total_selections=sum(x['producer'] is not None for x in items),
        total_publications=sum(x['publications'] for x in items),
        repeated_publications=sum(max(0, x['publications'] - 1) for x in items),
        fallback_publications=sum(x['fallback_publications'] for x in items),
        correct_abstention=ratio(negative, lambda x: x['correct_abstention'],
                                 lambda x: True, protocol),
        neural_selection_precision=ratio(labeled, lambda x: x['selected'],
                                         lambda x: x['neural'], protocol),
        verification_pass_rate=ratio(items, lambda x: x['verified'] is True,
                                     lambda x: x['verified'] is not None, protocol),
    )


def qualify(panel_path=None, outcomes_path=None):
    frozen, protocol_hash = read(PROTOCOL)
    protocol = frozen['protocol']
    items, identities = [], {}
    if panel_path is not None:
        panel, panel_hash = read(panel_path)
        outcomes, outcome_hash = read(outcomes_path)
        require(panel['schema'] == frozen['schema'] and panel['protocol_sha256'] == protocol_hash
                and panel['status'] == 'sealed' and nonempty(panel['oracle_version']),
                'panel is not sealed against the current protocol')
        require(outcomes['panel_sha256'] == panel_hash and sha256(outcomes['checkpoint_sha256'])
                and sha256(outcomes['trainer_sha256'])
                and re.fullmatch(r'[a-f0-9]{40}', outcomes['source_commit']) is not None,
                'outcomes are missing exact panel, model, binary or revision identity')
        for source in panel['sources'].values():
            for key in ('url', 'release', 'retrieved_at', 'license', 'schema_version'):
                require(nonempty(source[key]), f'missing source {key}')
            require(sha256(source['original_sha256']), 'missing original source hash')
        cases, observations = by_id(panel['cases']), by_id(outcomes['cases'])
        require(cases.keys() == observations.keys() and bool(cases),
                'outcomes must cover every sealed case once')
        for case_id, case in cases.items():
            require(case['source'] in panel['sources'] and sha256(case['input_sha256'])
                    and observations[case_id]['input_sha256'] == case['input_sha256'],
                    'case input identity mismatch')
            items.append(adjudicate(case, observations[case_id], protocol))
        identities = dict(panel_sha256=panel_hash, outcomes_sha256=outcome_hash,
                          checkpoint_sha256=outcomes['checkpoint_sha256'],
                          trainer_sha256=outcomes['trainer_sha256'],
                          source_commit=outcomes['source_commit'], oracle_version=panel['oracle_version'])
    modes = {mode: report_mode([x for x in items if x['mode'] == mode], protocol)
             for mode in protocol['modes']}
    qualified = all(mode['qualified'] for mode in modes.values())
    return dict(schema=frozen['schema'], qualified=qualified,
                status='qualified' if qualified else 'not_qualified',
                reason=None if qualified else (
                    'no_independently_labeled_sealed_panel' if not items
                    else 'insufficient_support_or_gate_failure'),
                protocol_sha256=protocol_hash, modes=modes, **identities)


def compare(panel_path, runs):
    # Each report validates all case and input identities against the same panel.
    reports = {}
    panel, panel_hash = read(panel_path)
    budget = panel['continuation_budget']
    require(type(budget) is int and budget >= 0, 'invalid sealed budget')
    for name, path in runs.items():
        outcomes, digest = read(path)
        current = outcomes['continuation_budget']
        require(type(current) is int and current >= 0, 'invalid continuation budget')
        require(current == budget, 'different continuation budgets')
        if name == 'rules':
            for case in outcomes['cases']:
                require(not (case['selection'] and case['selection']['producer'] == 'neural')
                        and all(p['producer'] != 'neural' for p in case['publications']),
                        'rule comparator used neural policy')
        report = qualify(panel_path, path)
        require(report['outcomes_sha256'] == digest, 'outcomes changed during scoring')
        require(report['panel_sha256'] == panel_hash, 'panel changed during scoring')
        reports[name] = report
    return dict(continuation_budget=budget, runs=reports)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--panel', type=Path)
    parser.add_argument('--outcomes', type=Path)
    parser.add_argument('--v1', type=Path)
    parser.add_argument('--rules', type=Path)
    args = parser.parse_args()
    if (args.panel is None) != (args.outcomes is None):
        parser.error('--panel and --outcomes must be supplied together')
    if (args.v1 or args.rules) and not (args.v1 and args.rules and args.outcomes):
        parser.error('comparison requires --v1, --rules, --panel and --outcomes')
    try:
        if args.v1:
            report = compare(args.panel, dict(v1=args.v1, rules=args.rules, challenger=args.outcomes))
        else:
            report = qualify(args.panel, args.outcomes)
        print(json.dumps(report, indent=2, allow_nan=False))
    except (KeyError, OSError, TypeError, ValueError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
