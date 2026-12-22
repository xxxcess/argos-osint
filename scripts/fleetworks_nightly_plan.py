"""Resolve per-target Venture inputs against a successful Nightly push.

Only a completed push in the upstream workflow can supply a reusable binary.
A previous PR, cache entry, branch name or mutable release alias cannot. The
index carries original run identities forward, even across no-op pushes.
"""

import argparse
from functools import cache
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import zipfile

from fleetworks_nightly_inputs import fingerprints
from fleetworks_nightly_publish import REPO, TARGETS
from fleetworks_qa_pack import unique_pairs

WORKFLOW = ".github/workflows/venture-nightly.yml"
PARTS = ("bbk", "vigil", "embedded", "assistant")
CORE = ("venture", "embedded", "assistant")
PRODUCTS = ("venture", "bbk", "vigil")


def api(path):
    return subprocess.check_output(
        ["gh", "api", f"repos/{REPO}/actions/{path}"], timeout=90,
    )


def trusted(run, before):
    return (run.get("repository", {}).get("full_name") == REPO
            and run.get("head_repository", {}).get("full_name") == REPO
            and run.get("head_branch") == "nightly" and run.get("event") == "push"
            and run.get("path") == WORKFLOW and run.get("status") == "completed"
            and run.get("conclusion") == "success" and 0 < run["run_number"] < before
            and re.fullmatch("[a-f0-9]{40}", run["head_sha"]) is not None)


def origin(run):
    return {"source": run["head_sha"], "run_id": str(run["id"]), "run_attempt": run["run_attempt"]}


def name(part, target, producer):
    source, run, attempt = producer["source"], producer["run_id"], producer["run_attempt"]
    if part == "assistant":
        return f"Fleetworks-Inbox-QA-Pack-{target}-{source}-{run}.{attempt}"
    return f"venture-{part}-{target}-{run}.{attempt}"


def artifacts(run, *, fetch=None):
    fetch = fetch or api
    rows = json.loads(fetch(f"runs/{run['id']}/artifacts?per_page=100"))["artifacts"]
    return {a["name"]: a for a in rows if not a["expired"] and a["workflow_run"]["id"] == run["id"]
            and a["workflow_run"]["head_sha"] == run["head_sha"]
            and re.fullmatch("sha256:[a-f0-9]{64}", a.get("digest") or "")}


def read_index(artifact, target, run):
    if artifact["size_in_bytes"] > 65536:
        raise ValueError("Oversized Venture index")
    raw = api(f"artifacts/{int(artifact['id'])}/zip")
    if "sha256:" + hashlib.sha256(raw).hexdigest() != artifact["digest"]:
        raise ValueError("Invalid Venture index digest")
    with zipfile.ZipFile(io.BytesIO(raw)) as source:
        if source.namelist() != ["index.json"] or source.infolist()[0].file_size > 65536:
            raise ValueError("Invalid Venture index layout")
        data = json.loads(source.read("index.json"), object_pairs_hook=unique_pairs)
    if (data["format"] != 1 or data["target"] != target or data["producer"] != origin(run)
            or set(data["keys"]) != set(PARTS) | {"venture"}
            or set(data["sources"]) != set(PARTS) or set(data["revisions"]) != set(PRODUCTS)
            or not all(re.fullmatch("[a-f0-9]{40}", rev) for rev in data["revisions"].values())):
        raise ValueError("Venture index identity changed")
    for key in data["keys"].values():
        if not re.fullmatch("[a-f0-9]{64}", key):
            raise ValueError("Invalid Venture fingerprint")
    return data


def baseline(before):
    listing = json.loads(api("workflows/venture-nightly.yml/runs?branch=nightly&event=push"
                             "&status=success&per_page=30"))["workflow_runs"]
    accepted = [run for run in listing if trusted(run, before)]
    return max(accepted, key=lambda r: r["run_number"], default=None)


def previous(target, before, *, pinned=None, fetch=None):
    fetch = fetch or api
    run = pinned or baseline(before)
    if not run:
        return None
    if not trusted(run, before):
        raise ValueError("Invalid Venture baseline")
    found = {run["id"]: artifacts(run, fetch=fetch)}
    origins = {run["id"]: origin(run)}
    index = found[run["id"]].get(name("index", target, origin(run)))
    if index is None:
        return None  # first deployment, or expired receipt
    data = read_index(index, target, run)
    for part, producer in data["sources"].items():
        if not producer:
            continue
        run_id = int(producer["run_id"])
        if run_id not in found:
            parent = json.loads(fetch(f"runs/{run_id}"))
            if (not trusted(parent, run["run_number"]) or parent["id"] != run_id
                    or parent["workflow_id"] != run["workflow_id"]):
                raise ValueError("Untrusted retained Venture component")
            found[run_id] = artifacts(parent, fetch=fetch)
            origins[run_id] = origin(parent)
        expected = origins[run_id]
        # Re-running failed jobs leaves the successful legs on an earlier
        # attempt. The verified index and artifact names pin that attempt.
        if (not 1 <= producer["run_attempt"] <= expected["run_attempt"]
                or producer != dict(expected, run_attempt=producer["run_attempt"])):
            raise ValueError("Unexpected component attempt")
        if name(part, target, producer) not in found[run_id]:
            data["sources"][part] = None  # rebuild expired components on demand
    return data


def select(target, current, keys, prior, *, bootstrap_only=False):
    old = prior["keys"] if prior else {}
    changed = {p for p, key in keys.items() if old.get(p) != key}
    products = [p for p in PRODUCTS if p in changed or (p == "venture" and changed.intersection(CORE))]
    # Before individual update delivery is available every changed product
    # still needs an installer, while its unchanged inputs are reusable.
    if products and bootstrap_only:
        products = list(PRODUCTS)
    # A new installer embeds both offline companions. Optional-only updates
    # never rebuild the desktop, Embedded, or Assistant just to bump a pin.
    required = set(PARTS) if "venture" in products else set(products)
    sources, builds = {}, []
    for part in PARTS:
        source = prior["sources"][part] if prior and part not in changed else None
        if part in required and not source:
            builds.append(part)
            source = current
        sources[part] = source
    revisions = {p: current["source"] if p in products else prior["revisions"][p] for p in PRODUCTS}
    return {"format": 1, "target": target, "producer": current, "keys": keys, "revisions": revisions,
            "products": products, "builds": builds, "sources": sources}


def output(plan):
    target = plan["target"]
    builds = plan["builds"]
    matrix = [part for part in builds if part != "assistant"]
    data = {"plan": plan, "matrix": matrix, "assistant": "assistant" in builds,
            "core": "venture" in plan["products"], "changed": bool(plan["products"])}
    for part, producer in plan["sources"].items():
        if producer:
            data[part + "_name"] = name(part, target, producer)
            data[part + "_run"] = producer["run_id"]
    return data


def pin_baseline(before):
    # Take a single snapshot so platforms never compare against different pushes.
    run = baseline(before)
    # Share raw run metadata only for this snapshot. Each target still checks
    # its own index, producer identities, attempts and artifact membership.
    fetch = cache(api)
    prior = {target: previous(target, before, pinned=run, fetch=fetch) for target in TARGETS} if run else {}
    if not prior or not all(prior.values()):
        return {}
    if len({tuple(sorted(data["revisions"].items())) for data in prior.values()}) != 1:
        raise ValueError("Inconsistent prior platform revisions")
    return prior


def resolve_attempt(plan, current):
    original = plan["producer"]
    if original == current:
        return plan
    if (original != dict(current, run_attempt=original["run_attempt"])
            or not 1 <= original["run_attempt"] < current["run_attempt"]):
        raise ValueError("Unexpected Venture plan producer")
    rows = artifacts({"id": int(current["run_id"]), "head_sha": current["source"]})
    sources = plan["sources"].copy()
    for part in plan["builds"]:
        for attempt in range(current["run_attempt"], original["run_attempt"] - 1, -1):
            producer = dict(current, run_attempt=attempt)
            if name(part, plan["target"], producer) in rows:
                sources[part] = producer
                break
        else:
            raise ValueError(f"Missing retried component {part}. Re-run all jobs.")
    return dict(plan, producer=current, sources=sources)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=TARGETS)
    parser.add_argument("--bootstrap-only", action="store_true")
    parser.add_argument("--resolve-attempt", action="store_true")
    args = parser.parse_args()
    source = os.environ["SOURCE"]
    if (os.environ["GITHUB_REPOSITORY"] != REPO
            or subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() != source):
        raise ValueError("Unexpected checkout for Venture")
    current = {"source": source, "run_id": os.environ["GITHUB_RUN_ID"],
               "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"])}
    if not args.target:
        pinned = pin_baseline(int(os.environ["GITHUB_RUN_NUMBER"]))
        with open(os.environ["GITHUB_OUTPUT"], "a") as outputs:
            print("baseline=" + json.dumps(pinned, separators=(",", ":")), file=outputs)
        return
    if args.resolve_attempt:
        plan = resolve_attempt(json.loads(os.environ["INITIAL_PLAN"]), current)
    else:
        prior = json.loads(os.environ["BASELINE"]).get(args.target)
        plan = select(args.target, current, fingerprints(source, args.target), prior,
                      bootstrap_only=args.bootstrap_only)
    with open(os.environ["GITHUB_OUTPUT"], "a") as outputs:
        for key, value in output(plan).items():
            encoded = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
            print(f"{key}={encoded}", file=outputs)
    path = Path(os.environ["RUNNER_TEMP"]) / "index.json"
    path.write_text(json.dumps(plan, sort_keys=True) + "\n")
    if args.resolve_attempt:
        return
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        print(f"### Venture · {args.target}", file=summary)
        print("Update candidates — " + (", ".join(plan["products"]) or "none"), file=summary)
        for part, producer in plan["sources"].items():
            if producer:
                action = "build" if part in plan["builds"] else "retain"
                print(f"- {part} · {action} · {producer['source']} · run {producer['run_id']}", file=summary)


if __name__ == "__main__":
    main()
