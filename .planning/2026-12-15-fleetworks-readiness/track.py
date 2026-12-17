"""Render a work queue alongside the unchanged Fleetworks qualification rubric."""
import argparse
import contextlib
import csv
import io
import re
from collections import Counter
from pathlib import Path

import readiness

KIT = Path(__file__).resolve().parent
ROOT = KIT.parents[1]
LANES = {
    "engineering": "Engineering", "replay": "Regression and replay",
    "performance": "Performance", "platform": "Platform verification",
    "evaluator": "Independent evaluation", "study": "Participant study",
}
STATES = {"open": "Open", "partial": "Partial", "external": "External", "verified": "Verified"}


def load():
    gates = readiness.read(KIT / "gates.json")
    ledger = readiness.read(KIT / "ledger.json")
    receipts = readiness.read(KIT / "replay-receipts.json")
    with (KIT / "work.csv").open(newline="", encoding="utf8") as stream:
        tasks = list(csv.DictReader(stream))
    validate(ledger, receipts, tasks)
    return gates, ledger, receipts, tasks


def validate(ledger, receipts, tasks):
    # Incomplete is a valid assessment. The existing validator rejects stale passes.
    with contextlib.redirect_stdout(io.StringIO()):
        readiness.assess(ledger)
    check = readiness.require
    rev = ledger["revision"]
    check(rev and receipts["revision"] == rev, "Mismatched receipt revision")
    logs = {v["name"]: v for v in receipts["logs"].values()}
    check(len(logs) == len(receipts["logs"]), "Duplicate receipt name")
    counts = Counter()
    seen = set()
    for item in tasks:
        gate, slug, state = item["gate"], item["id"], item["state"]
        key = f"{gate}/{slug}"
        check(gate in ledger["checks"] and re.fullmatch("[a-z0-9]+(-[a-z0-9]+)*", slug), key)
        check(key not in seen, f"Duplicate {key}")
        seen.add(key)
        counts[gate] += 1
        check(state in STATES and item["lane"] in LANES, key)
        check(item["task"].strip() and item["proof"].strip() and None not in item, key)
        src = item["source"]
        if state == "verified":
            check(item["verified_revision"] == rev, f"Stale task {key}")
            check(src in logs, f"No receipt for {key}")
            run = logs[src]
            check(re.fullmatch("[0-9a-f]{64}", run["sha256"]) and run["command"], key)
            check(not run["failures"] and run["results"] and
                  all(line.startswith("test result: ok.") for line in run["results"])
                  and any(re.match(r"test result: ok\. [1-9]", line) for line in run["results"]),
                  f"Missing or failing test result for {key}")
        else:
            check(item["verified_revision"] == "", key)
            if state == "partial":
                path = ROOT / src
                check(path.resolve().is_relative_to(ROOT) and path.is_file(), f"Missing {key} {src}")
            else:
                check(not src, key)
    for gate in ledger["checks"]:
        check(counts[gate] >= 2, f"Unsliced {gate}")


def board(gates, ledger, receipts, tasks):
    rev = ledger["revision"]
    base = "https://github.com/xxxcess/argos-osint"
    yield "# Fleetworks readiness"
    yield f"Development snapshot [{rev[:8]}]({base}/commit/{rev}). [Work list](work.csv) · [Receipts](replay-receipts.json) · [Ledger](ledger.json) · [Rubric](gates.json) · [Later runs on separate revisions](follow-up.md)"
    yield ("**Verified** means a specific development check passed on this revision. "
           "**Partial** links to work that still needs proof. **Open** needs implementation or a run. "
           "**External** needs an evaluator, participants or platform access. "
           "Only reviewed ledger entries earn points. Each component needs all five mandatory gates and at least 90 points. "
           "Extension work cannot replace mandatory gates.")
    checks = ledger["checks"]
    mandatory = {k for c in gates.values() for k, v in c["checks"].items() if v["required"]}
    passed = {k for k, v in checks.items() if v["status"] == "pass"}
    total = sum(i["gate"] in mandatory for i in tasks)
    done = sum(i["state"] == "verified" and i["gate"] in mandatory for i in tasks)
    yield f"**{done} of {total} mandatory tasks verified ({done/total:.0%}).** This percentage counts tasks equally. It measures verification coverage only."
    yield f"**{len(passed & mandatory)} of {len(mandatory)} mandatory gates passed.** Task counts below exclude extensions. The sections include all tasks."
    yield "## Component progress"
    yield "|Component|Mandatory gates|Evidence points|Verified tasks|Partial|Open|External|\n|---|---:|---:|---:|---:|---:|---:|"
    for code, component in gates.items():
        rules = component["checks"]
        counts = Counter(i["state"] for i in tasks if i["gate"] in rules and i["gate"] in mandatory)
        points = sum(rules[k]["points"] for k in passed & rules.keys())
        label = f"{points}/100" if any(checks[k]["status"] != "unknown" for k in rules) else "Unassessed"
        yield (f"|[{component['name']}](#{code.lower()})|{len(passed & mandatory & rules.keys())}/5|{label}|"
               f"{counts['verified']}/{counts.total()} ({counts['verified']/counts.total():.0%})|{counts['partial']}|{counts['open']}|{counts['external']}|")
    yield "## Work by responsibility"
    yield "|Section|Verified|Partial|Open|External|\n|---|---:|---:|---:|---:|"
    for lane, title in LANES.items():
        counts = Counter(i["state"] for i in tasks if i["lane"] == lane and i["gate"] in mandatory)
        yield f"|{title}|{counts['verified']}|{counts['partial']}|{counts['open']}|{counts['external']}|"
    yield "## Release blockers"
    for blocker in ledger["blockers"] or []:
        yield "- " + blocker
    for code, component in gates.items():
        yield "## " + code
        yield f"**{component['name']}** · [Back to overview](#component-progress)"
        for key, rule in component["checks"].items():
            row = checks[key]
            kind = "mandatory" if rule["required"] else "extension"
            yield f"### {key} · {kind} · {rule['points']} points · {row['status']}"
            yield rule["criteria"]
            if row["actual"]:
                yield "> " + row["actual"]
            yield "|Task|Work|Proof needed|State|\n|---|---|---|---|"
            for i in tasks:
                if i["gate"] != key:
                    continue
                label = STATES[i["state"]]
                if i["state"] == "partial":
                    label = f"[{label}]({base}/blob/{rev}/{i['source']})"
                if i["state"] == "verified":
                    label = f"[{label}](replay-receipts.json) · {i['source'][6:-4]}"
                yield f"|`{i['id']}` · {i['task']}|{LANES[i['lane']]}|{i['proof']}|{label}|"


def render(data):
    lines = []
    for line in board(*data):
        if lines and not line.startswith(("|", "- ")):
            lines.append("")
        if line.startswith(("|", "- ")) and not lines[-1].startswith(("|", "- ")):
            lines.append("")
        lines.append(line)
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="Regenerate the Markdown overview")
    parser.add_argument("--component")
    parser.add_argument("--lane", choices=LANES)
    parser.add_argument("--state", choices=STATES)
    parser.add_argument("--extensions", action="store_true")
    args = parser.parse_args()
    data = load()
    if args.write:
        (KIT / "work.md").write_text(render(data), encoding="utf8")
    else:
        gates, _, _, tasks = data
        if args.component and args.component not in gates:
            parser.error("Unknown component")
        for item in tasks:
            code = item["gate"].split("-")[0]
            if args.component and code != args.component:
                continue
            if not args.extensions and not gates[code]["checks"][item["gate"]]["required"]:
                continue
            if args.lane and item["lane"] != args.lane or args.state and item["state"] != args.state:
                continue
            print(f"{item['gate']}/{item['id']}  {item['state']}  {item['task']} — {item['proof']}")
