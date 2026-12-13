"""Verify the frozen public holdout and grade externally supplied answers offline."""

import argparse
import csv
from decimal import Decimal
import hashlib
import io
import json
from pathlib import Path
import sqlite3

ROOT = Path(__file__).resolve().parent

# Only the grader sees this table. The answers were calculated independently
# from the CSV records and frozen. SQL is internal, never read from a submission.
CHECKS = {
    'penguins.missing': (2, "SELECT count(*) FROM penguins WHERE body_mass_g = 'NA'"),
    'penguins.group': ('Biscoe', """SELECT island FROM penguins WHERE species = 'Gentoo'
                                    GROUP BY island ORDER BY count(*) DESC LIMIT 1"""),
    'weather.maximum': ('2015-03-15', "SELECT date FROM weather ORDER BY precipitation+0 DESC LIMIT 1"),
    'weather.freeze': (26, "SELECT count(*) FROM weather WHERE date LIKE '2013-%' AND temp_min+0 < 0"),
    'airports.subset': (22, "SELECT count(*) FROM airports WHERE iso_country='MW' AND type='small_airport'"),
    'airports.quality': ('MZ', """SELECT iso_country FROM airports WHERE elevation_ft=''
                                 GROUP BY iso_country ORDER BY count(*) DESC LIMIT 1"""),
    'carbon.threshold': ('2015-02', "SELECT min(Date) FROM carbon WHERE Average+0 > 400"),
    'carbon.change': (Decimal('90.73'), """SELECT round(
        (SELECT Average FROM carbon WHERE Date='2025-12') -
        (SELECT Average FROM carbon WHERE Date='1979-01'), 2)"""),
    'wti.negative': (1, "SELECT count(*) FROM wti WHERE Price+0 < 0"),
    'wti.minimum': ('2020-04-20', "SELECT Date FROM wti ORDER BY Price+0 LIMIT 1"),
    'population.sum': (42970242, """SELECT sum(Value+0) FROM population
                                    WHERE Year='2024' AND "Country Code" IN ('MWI','ZMB')"""),
    'population.maximum': ('IND', """SELECT "Country Code" FROM population
                                     WHERE Year='2000' ORDER BY Value+0 DESC LIMIT 1"""),
    'gdp.maximum': (2023, """SELECT Year+0 FROM gdp WHERE "Country Code"='MWI'
                             ORDER BY Value+0 DESC LIMIT 1"""),
    'gdp.threshold': (8, "SELECT count(*) FROM gdp WHERE Year='2024' AND Value+0 >= 1000000000000"),
    'events.missing': (110, "SELECT count(*) FROM events WHERE felt=''"),
    'events.filter': (30, "SELECT count(*) FROM events WHERE depth_km+0 > 100 AND mag+0 >= 4"),
    'economies.join': (522, """SELECT round((g.Value+0.0)/p.Value) FROM gdp g
        JOIN population p USING ("Country Code", Year) WHERE "Country Code"='MWI' AND Year='2024'"""),
}


def unique(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError(f'duplicate key: {key}')
        result[key] = value
    return result


def read(path):
    return json.loads(path.read_text(encoding='utf-8'), object_pairs_hook=unique, parse_float=Decimal)


def load_table(db, root, name, meta):
    if not name.isalpha() or meta['file'] != f'snapshots/{name}.csv':
        raise ValueError(f'invalid snapshot path for {name}')
    raw = (root / meta['file']).read_bytes()
    if hashlib.sha256(raw).hexdigest() != meta['sha256']:
        raise ValueError(f'snapshot drift in {name}')
    rows = csv.reader(io.StringIO(raw.decode('utf-8'), newline=''), strict=True)
    fields = next(rows, None)
    if not fields or fields != meta['columns']:
        raise ValueError(f'schema drift in {name}')
    columns = ', '.join('"' + field.replace('"', '""') + '" TEXT' for field in fields)
    db.execute(f'CREATE TABLE "{name}" ({columns})')
    db.executemany(f'INSERT INTO "{name}" VALUES ({", ".join("?" for _ in fields)})', rows)
    if db.execute(f'SELECT count(*) FROM "{name}"').fetchone()[0] != meta['rows']:
        raise ValueError(f'row count drift in {name}')


def verify(root=ROOT):
    manifest, tasks = read(root / 'manifest.json'), read(root / 'tasks.json')
    datasets = manifest['datasets']
    if manifest['usage'] != 'evaluation_only' or manifest['version'] != 1:
        raise ValueError('expected evaluation-only snapshots v1')
    if set(tasks) != set(CHECKS) or {d for t in tasks.values() for d in t['datasets']} != set(datasets):
        raise ValueError('task coverage mismatch')
    db = sqlite3.connect(':memory:')
    try:
        for name, meta in datasets.items():
            load_table(db, root, name, meta)
        for key, (expected, query) in CHECKS.items():
            result = db.execute(query).fetchall()
            if len(result) != 1:
                raise ValueError(f'expected one reference answer for {key}')
            actual = result[0][0]
            if isinstance(actual, float):
                actual = Decimal(str(actual))
            if actual != expected:
                raise ValueError(f'reference mismatch for {key}')
    finally:
        db.close()
    return {'snapshots': len(datasets), 'rows': sum(d['rows'] for d in datasets.values()),
            'reference_checks': len(CHECKS)}


def score(answers):
    if not isinstance(answers, dict) or answers.keys() - CHECKS.keys():
        raise ValueError('expected a JSON object with known task IDs')
    correct = missing = 0
    for key, (expected, _) in CHECKS.items():
        answer = answers.get(key)
        if answer is None:
            missing += 1
        elif type(answer) not in (str, int, Decimal) or isinstance(answer, Decimal) and not answer.is_finite():
            raise ValueError(f'invalid answer type for {key}')
        elif answer == expected:
            correct += 1
    return {'correct': correct, 'incorrect': len(CHECKS) - correct - missing,
            'unanswered': missing, 'total': len(CHECKS)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--score', type=Path, help='JSON object of candidate answers by task ID')
    args = parser.parse_args()
    try:
        report = verify()
        if args.score:
            report['candidate'] = score(read(args.score))
    except (OSError, ValueError, KeyError, sqlite3.Error, csv.Error) as exc:
        parser.error(str(exc))
    print(json.dumps(report))


if __name__ == '__main__':
    main()
