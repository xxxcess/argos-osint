"""Export pseudonymous HTTP request events from pinned public-page HAR fixtures.

Usage: python har_stream.py > requests.csv
Only the eight source archives are retrieved. No recorded URL is followed.
Do not preserve raw archives, request paths, cookies, query values, or headers.
"""
import csv
import datetime
import hashlib
import json
from pathlib import Path
import sys
from urllib.parse import urlsplit
from urllib.request import urlopen


FIELDS = ("stream", "at_ms", "host", "subject", "status", "method", "duration_ms")


def events(name, raw):
    """Reset each HAR page. Keep separate repeats and preserve timestamp ties."""
    pages = {}
    for event in json.loads(raw)["log"]["entries"]:
        request = event["request"]
        url = urlsplit(request["url"])
        if url.scheme not in {"http", "https"} or not url.hostname:
            continue
        starts = datetime.datetime.fromisoformat(event["startedDateTime"].replace("Z", "+00:00"))
        if starts.tzinfo is None:
            raise ValueError("Missing timestamp offset")
        time = round(starts.timestamp() * 1000)
        group = pages.setdefault(event.get("pageref"), [])
        group.append((time, url.hostname, request["url"], event["response"]["status"],
                      request["method"], round(event["time"])))
    for page, group in enumerate(pages.values(), start=1):
        hosts, subjects = {}, {}
        for start, host, url, status, method, duration in sorted(group, key=lambda x: x[0]):
            h = hosts.setdefault(host, len(hosts) + 1)
            u = subjects.setdefault(url, len(subjects) + 1)
            yield (f"{name}-{page}", start, f"h{h}.invalid", f"url-{u}", status,
                   method, duration)


def main():
    manifest = json.loads(Path(__file__).with_name("har_sources.json").read_text())
    out = csv.writer(sys.stdout, lineterminator="\n")
    out.writerow(FIELDS)
    for name, info in manifest.items():
        with urlopen("https://raw.githubusercontent.com/" + info["path"], timeout=30) as f:
            raw = f.read(2_000_000)
        if hashlib.sha256(raw).hexdigest() != info["sha256"]:
            raise ValueError(f"Archive digest mismatch for {name}")
        rows = list(events(name, raw))
        if len(rows) != info["requests"]:
            raise ValueError(f"Unexpected number of requests in {name}")
        out.writerows(rows)


if __name__ == "__main__":
    main()
