"""Profile, support and oracle routines excerpted from Workstation-Lab workstation/run.py."""

import datetime as dt
import math
import re
from collections import Counter
from dataclasses import dataclass
from itertools import pairwise, product

TOKEN = re.compile("[a-z0-9]+")
ID = {"id", "key", "uuid", "code", "outcome", "target", "label", "status"}
ORDER = {"turn", "sequence", "step"}
META = {
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "week",
    "serial",
    "identifier",
    "ordinal",
    "row",
    "rowname",
    "rownames",
    "rowid",
    "index",
    "seq",
    "sequence",
    "zipcode",
    "zip",
    "fips",
    "yearmonth",
    "objectid",
}
MEASURE_HINT = {
    "amount",
    "count",
    "duration",
    "seconds",
    "minutes",
    "hours",
    "total",
    "value",
    "cost",
    "price",
    "weight",
    "volume",
}
GROUP_HINT = {"region", "carrier", "site", "group", "category"}


def numeric(v):
    if not v or v[0] not in "-+.0123456789":
        return None
    try:
        x = float(v)
        return x if math.isfinite(x) else None
    except ValueError:
        return None


def dates(vs, fmt=None):
    given = [x for x in vs if x]
    if not given:
        return [None] * len(vs)
    if fmt is None:
        if sum(x.count("-") == 2 for x in given) >= len(vs) * 0.8:
            fmt = "iso"
        elif sum(x.count("/") == 2 for x in given) >= len(vs) * 0.8:
            parts = [
                int(x.split("/")[0])
                for x in given
                if "/" in x and x.split("/")[0].isdigit()
            ]
            fmt = (
                "ymdh"
                if parts and min(parts) > 999
                else "dmy"
                if parts and max(parts) > 12
                else "mdy"
            )
        elif (
            sum(bool(re.match("^[A-Z][a-z]{2} [0-9]{1,2} [0-9]{4}$", x)) for x in given)
            >= len(vs) * 0.8
        ):
            fmt = "mon"
        else:
            return [None] * len(vs)

    def parse(x):
        try:
            if fmt == "iso":
                d = dt.date.fromisoformat(x)
            elif fmt == "mon":
                d = dt.datetime.strptime(x, "%b %d %Y").date()
            else:
                a, b, c = map(int, x.split()[0].split("/"))
                y, m, d = (
                    (a, b, c)
                    if fmt == "ymdh"
                    else (c, a, b)
                    if fmt == "mdy"
                    else (c, b, a)
                )
                d = dt.date(y + (2000 if y < 69 else 1900 if y < 100 else 0), m, d)
            return (d.toordinal() - 1) // 7
        except (ValueError, IndexError):
            return None

    return [parse(x) for x in vs]


def missing(x):
    x = x.strip()
    return "" if x in ("NA", "N/A", "NULL", "NaN") else x


@dataclass
class Col:
    key: str
    values: list

    def __post_init__(self):
        v = self.values
        self.t = set(TOKEN.findall(self.key.lower()))
        self.nums = [numeric(x) for x in v]
        self.floats = [x for x in self.nums if x != None]
        self.weeks = dates(v)
        w = Counter(x for x in self.weeks if x != None)
        self.last = sorted(w)[-2:]
        self.nweek = sum(w.values())
        self.weak = min((w[i] for i in self.last), default=0)
        cnt = Counter(x for x in v if x)
        self.dist = len(cnt)
        self.n = sum(cnt.values())
        self.num = len(self.floats)
        self.freq = sum(c >= 2 for c in cnt.values())
        self.share = max(cnt.values(), default=0) / len(v)
        self.decimal = any(not x.is_integer() for x in self.floats)
        self.support = (self.dist > 2, self.decimal or self.freq > 0, self.num)

    def block(self):
        if self.t & META or self.key == "":
            return True
        # Sequential row counters, increasing or decreasing.
        a = self.floats
        return (
            len(a) >= 10
            and self.dist == len(a)
            and not self.decimal
            and all(y - x == a[1] - a[0] for x, y in pairwise(a))
        )

    def features(self):
        a = self.floats
        n = len(self.values)
        return [
            self.dist / n,
            self.n / n,
            self.num / n,
            self.share,
            self.freq / n,
            self.decimal,
            self.dist == 2,
            self.dist <= 6,
            self.dist == self.n,
            bool(self.t & ID),
            bool(self.t & META),
            bool(self.t & MEASURE_HINT),
            bool(self.t & GROUP_HINT),
            self.nweek / n,
            sum(map(len, self.values)) / n / 20,
            sum(x > y for x, y in pairwise(a)) / n,
            sum(x < y for x, y in pairwise(a)) / n,
        ]


def profile(header, rows):
    return [Col(h, [missing(x) for x in col]) for h, col in zip(header, zip(*rows))]


def proxy_key(cols, m):
    # Detect near-bijective lookup codes using repeated text values only.
    # Requiring six recurring values avoids most tiny one-off coincidences.
    if m.dist < 6:
        return False
    for col in cols:
        if col.num or col.nweek or col.freq < 6 or col.dist != m.dist:
            continue
        pairs = [(x, y) for x, y in zip(col.values, m.nums) if x and y != None]
        if len(pairs) >= 0.8 * len(m.values) and len(set(pairs)) == m.dist:
            return True
    return False


def eligible(cols, guard):
    n = len(cols[0].values)
    cutoff = n - n // 5
    d = [
        c
        for c in cols
        if c.nweek >= cutoff and len(c.last) == 2 and c.last[0] + 1 == c.last[1]
    ]
    g = [
        c
        for c in cols
        if c.n >= cutoff
        and c.nweek == 0
        and c.freq >= 2
        and c.num < c.n
        and not c.t & ID
        and not (guard and c.block())
    ]
    m = [
        c
        for c in cols
        if c.num >= cutoff
        and c.dist >= 2
        and not c.t & (ID | ORDER)
        and not (guard and (c.block() or proxy_key(cols, c)))
    ]
    d.sort(
        key=lambda c: (
            -c.weak,
            -c.nweek,
            -bool(c.t & {"date", "time", "timestamp"}),
            c.key,
        )
    )
    g.sort(key=lambda c: (-(c.dist <= 6), -c.dist, -bool(c.t & GROUP_HINT), c.key))
    m.sort(key=lambda c: (*(-s for s in c.support), -bool(c.t & MEASURE_HINT), c.key))
    return d[:6], g[:6], m[:6]


def support(d, g, m):
    groups = Counter()
    counts = [Counter(), Counter()]
    for w, x, y in zip(d.weeks, g.values, m.nums):
        if w is None or not x or y is None:
            continue
        groups[x] += 1
        if w in d.last:
            counts[w - d.last[0]][x] += 1
    n = len(g.values)
    total = sum(groups.values())
    if (
        total < n - n // 5
        or sum(v >= 2 for v in groups.values()) < 2
        or min(sum(c.values()) for c in counts) < 2
    ):
        return None
    recurring = sum(min(counts[0][k], counts[1][k]) >= 2 for k in counts[0]) >= 2
    return recurring, total * 20 // n


def oracle(s, h, rows):
    # Separate exhaustive evaluator, with source-declared roles + date format, no six-column cap.
    data = {key: [missing(x) for x in col] for key, col in zip(h, zip(*rows))}
    r = s["roles"]
    valid = {"within": set(), "mix": set()}
    for field in r["date"]:
        weeks = dates(data[field], s["date_format"])
        ws = sorted(set(weeks) - {None})[-2:]
        if len(ws) != 2 or ws[1] - ws[0] != 1:
            continue
        for group, measure in product(r["group"], r["measure"]):
            pairs = [
                (w, g, numeric(m))
                for w, g, m in zip(weeks, data[group], data[measure])
                if w is not None and g and numeric(m) is not None
            ]
            if len(pairs) < 0.8 * len(rows) or len({m for _, _, m in pairs}) < 2:
                continue
            first, second = [
                Counter(g for w, g, _ in pairs if w == bucket) for bucket in ws
            ]
            if min(sum(first.values()), sum(second.values())) < 2:
                continue
            if sum(c >= 2 for c in Counter(g for _, g, _ in pairs).values()) < 2:
                continue
            roles = (field, group, measure)
            valid["mix"].add(roles)
            if sum(c >= 2 for c in (first & second).values()) >= 2:
                valid["within"].add(roles)
    return valid
