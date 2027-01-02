"""Real, disjoint source panels. Calendar and role adapters are fixed before fitting."""
import csv
import datetime as dt
from collections import Counter
from pathlib import Path
from statistics import fmean, pstdev

PARTITIONS = {
    "train": ("air", "apple", "seattle", "taxis", "football", "hotel_bookings"),
    "tune": ("quakes", "mta", "weather_perth"),
    "test": ("nycb", "bikes", "Weather", "brent"),
}


def records(directory, source):
    # Each row supplies time, candidate grouping fields, a measure and a
    # candidate target. Targets are observations, not recommendation labels.
    previous = None
    with Path(directory, source + ".csv").open(encoding="utf-8", newline="") as stream:
        for r in csv.DictReader(stream):
            if source == "seattle":
                yield r["date"], [r["weather"]], r["temp_max"], float(r["precipitation"]) > 0
            elif source == "apple":
                yield r["Date"], [r["direction"]], r["AAPL.Volume"], r["direction"]
            elif source == "air":
                d = dt.date(1973, int(r["Month"]), int(r["Day"]))
                yield str(d), [d.strftime("%b")], r["Wind"], int(r["Temp"]) >= 80
            elif source == "taxis":
                yield r["pickup"], [r["payment"], r["pickup_borough"]], r["fare"], r["color"]
            elif source == "football":
                d = dt.datetime.strptime(r["Date"], "%a %b %d %Y").date()
                home, away = map(int, r["FT"].split("-"))
                yield str(d), [r["Team 1"], str(home > away)], home + away, home > away
            elif source == "hotel_bookings":
                d = dt.datetime.strptime("{arrival_date_year} {arrival_date_month} "
                                         "{arrival_date_day_of_month}".format(**r), "%Y %B %d")
                yield str(d.date()), [r["hotel"], r["meal"]], r["lead_time"], r["is_canceled"]
            elif source == "quakes":
                d = (dt.datetime.strptime(r["Date"], "%m/%d/%Y").date() if "/" in r["Date"]
                     else dt.date.fromisoformat(r["Date"][:10]))
                yield str(d), [str(float(r["Latitude"]) > 0)], r["Magnitude"], float(r["Longitude"]) > 0
            elif source == "mta":
                d = dt.date.fromisoformat(r["Date"])
                day = d.weekday() >= 5
                yield str(d), [str(day)], r["Subways: Total Estimated Ridership"], day
            elif source == "weather_perth":
                d = dt.date(int(r["year"]), 1, 1) + dt.timedelta(days=int(r["day_of_year"]) - 1)
                yield str(d), [r["windgustdir"], r["raintoday"]], r["maxtemp"], r["raintomorrow"]
            elif source == "nycb":
                start = dt.datetime.fromisoformat(r["start_time"])
                duration = (dt.datetime.fromisoformat(r["stop_time"]) - start).total_seconds()
                yield r["start_time"], [r["type"], "station_" + r["start_station"]], duration, r["type"]
            elif source == "bikes":
                yield r["date"], [r["weather_cat"], r["weekend"]], r["rides"], r["weekend"]
            elif source == "Weather":
                yield r["date"], [r["city"], r["events"]], r["high_temp"], "Rain" in r["events"]
            elif source == "brent":
                if r["Price"]:
                    price = float(r["Price"])
                    if previous is not None:
                        yield r["Date"], [str(price > previous)], price, price > previous
                    previous = price
            else:
                raise ValueError(source)


def windows(data_dir, split):
    for source in PARTITIONS[split]:
        rows = sorted(records(data_dir, source), key=lambda r: r[0])[:4800]
        # Uniform cap prevents one long stream from dominating the sample.
        for start in range(0, len(rows) - 59, 80):
            batch = rows[start:start + 80]
            dates, groups, values, labels = zip(*batch)
            yield source, str(start), dates, list(zip(*groups)), list(map(float, values)), list(map(str, labels))


def week(day):
    return (dt.date.fromisoformat(day[:10]).toordinal() - 1) // 7


def week_audit(dates, group, values):
    """Execute the grouped comparison. Also challenge it by removing one day."""
    buckets = {}
    for date, name, value in zip(dates, group, values, strict=True):
        rows = buckets.setdefault(week(date), [])
        if name:
            rows.append((date[:10], name, value))
    latest = sorted(buckets)[-2:]
    if len(latest) < 2 or latest[1] != latest[0] + 1:
        return False, False, False
    a, b = (buckets[w] for w in latest)
    counts = [Counter(g for _, g, _ in rows) for rows in (a, b)]
    executable = min(len(a), len(b)) >= 2 and max(map(len, counts)) <= 128
    shared = sum(n >= 2 for n in (counts[0] & counts[1]).values())
    if not executable:
        return False, False, False

    def mean(rows):
        return fmean(v for _, _, v in rows)

    delta = mean(b) - mean(a)
    stable = delta != 0
    for rows, other, sign in [(a, b, -1), (b, a, 1)]:
        for day in {d for d, _, _ in rows}:
            left = [r for r in rows if r[0] != day]
            if len(left) < 2 or (mean(left) - mean(other)) * delta * sign <= 0:
                stable = False
    return True, shared >= 2, stable


def label_audit(dates, labels):
    n = len(dates)
    a, b = 3 * n // 5, 4 * n // 5
    if n < 40 or dates[a - 1] == dates[a] or dates[b - 1] == dates[b]:
        return False
    parts = [labels[:a], labels[a:b], labels[b:]]
    return len(set(labels)) == 2 and all(
        len(c := Counter(part)) == 2 and min(c.values()) >= 2 for part in parts
    )


def generalizes(values, labels):
    """Freeze a one-variable classifier on the initial 60%. Score later rows only."""
    a, b = 3 * len(values) // 5, 4 * len(values) // 5
    classes = sorted(set(labels[:a]))
    if len(classes) != 2:
        return False
    centers = [fmean(x for x, y in zip(values[:a], labels[:a]) if y == c) for c in classes]
    cut = fmean(centers)
    positive = classes[centers[1] > centers[0]]
    majority = Counter(labels[:a]).most_common(1)[0][0]
    for i, j in [(a, b), (b, len(labels))]:
        pred = sum((x > cut) == (y == positive) for x, y in zip(values[i:j], labels[i:j]))
        if pred <= labels[i:j].count(majority):
            return False
    return True


def profile(tags, values):
    cnt = Counter(tags)
    n = len(tags)
    shares = [v / n for v in cnt.values()]
    total = pstdev(values) or 1
    centers = [fmean(v for t, v in zip(tags, values) if t == c) for c in cnt]
    return [len(cnt) / n, max(shares), min(shares), sum(p*p for p in shares),
            sum(a != b for a, b in zip(tags, tags[1:])) / n,
            (max(centers) - min(centers)) / total, len(set(values)) / n]


def week_features(dates, group, values):
    # No boolean pass flag, robust outcome, or native recommendation is a feature.
    periods = list(map(week, dates))
    vectors = []
    for w in [max(periods) - 1, max(periods)]:
        rows = [(d[:10], g, v) for d, g, v, t in zip(dates, group, values, periods) if t == w and g]
        vectors.append(([g for d, g, v in rows], [v for d, g, v in rows], len({d for d, g, v in rows})))
    (a, u, da), (b, v, db) = vectors
    ca, cb = Counter(a), Counter(b)
    means = [fmean(q) if q else 0 for q in (u, v)]
    sd = pstdev(u + v) if u or v else 0
    return profile(group, values) + [
        len(u), len(v), da, db, len(ca), len(cb), len(ca.keys() & cb.keys()),
        sum((ca & cb).values()) / max(1, len(u) + len(v)),
        sum(min(ca[k], cb[k]) ** 0.5 for k in sorted(ca.keys() & cb.keys())),
        abs(means[0] - means[1]) / (sd or 1),
        abs(means[0] - means[1]) / (pstdev(values) or 1),
        (max(u + v) - min(u + v)) / (sd or 1) if u or v else 0,
    ]


def readiness_features(dates, labels, values):
    n = len(labels)
    pieces = [labels[i:i + n // 5] for i in range(0, n - n // 5 + 1, n // 5)]
    return profile(labels, values) + [
        len(set(dates)) / n, max(Counter(dates).values()) / n,
        *[max(Counter(p).values()) / len(p) for p in pieces[:5]],
    ]
