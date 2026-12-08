#!/usr/bin/env python3
"""Render one canonical Linux Actions verification job for a Depot review."""

import argparse
import json
import re
from pathlib import Path

WORKFLOWS = Path(".github/workflows")
LANES = {
    "native": ("fleetworks-native-linux.yml", "native_linux"),
    "pack": ("fleetworks-inbox-qa-pack.yml", "linux"),
    "embedded": ("embedded.yml", "embedded"),
    "server": ("gsd-nightly-core.yml", "server"),
    "bert": ("atlas-bert.yml", "runtime"),
    "web": ("intel-web.yml", "web"),
}
ARCHITECTURES = {
    "amd64": ("depot-ubuntu-24.04-8", "x86_64", "x86_64-unknown-linux-gnu", "ELF 64-bit.*x86-64"),
    "arm64": ("depot-ubuntu-24.04-arm-8", "aarch64", "aarch64-unknown-linux-gnu", "ELF 64-bit.*(aarch64|ARM aarch64)"),
}


def expression(value):
    return f"fromJSON('{json.dumps(value, separators=(',', ':'))}')"


def render(lane, arch, sha, run_id, source_ref, *, full=False, capture_ui=False, scoped=False,
           storage=False, queue=False, development=False, release_version="", inbox_qa=False,
           probe_all_models=False):
    if not re.fullmatch(r"(?!0{40}$)[a-f0-9]{40}", sha):
        raise ValueError("Review requires the exact nonzero source SHA")
    if not re.fullmatch(r"[1-9][0-9]*", run_id):
        raise ValueError("Review requires the caller's Actions run ID")
    if not re.fullmatch(r"refs/heads/[^\x00-\x20\x7f]+", source_ref):
        raise ValueError("Review requires the caller's source branch ref")
    if lane in {"web", "native"} and arch != "amd64":
        raise ValueError(f"The {lane} lane uses the AMD64 sandbox")
    if release_version and (
        lane != "native" or len(release_version) > 160
        or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?(?:\+[A-Za-z0-9.-]+)?",
                            release_version)
    ):
        raise ValueError("A native release requires a valid release version")
    runner, machine, target, executable = ARCHITECTURES[arch]
    filename, job = LANES[lane]
    source = (WORKFLOWS / filename).read_text(encoding="utf-8")
    header, separator, jobs = source.partition("\njobs:\n")
    blocks = re.split(r"(?m)^  ([a-zA-Z0-9_-]+):\n", jobs)
    if not separator or blocks[1::2].count(job) != 1:
        raise ValueError(f"Expected one canonical {job} job in {filename}")
    body = dict(zip(blocks[1::2], blocks[2::2]))[job]
    guard = {
        "server": "    if: inputs.server && inputs.review-runner == 'github'\n",
        "pack": "    if: endsWith(inputs.target, '-linux-gnu')\n",
    }.get(lane)
    if guard:
        if body.count(guard) != 1:
            raise ValueError(f"The canonical {job} job selection changed")
        body = body.replace(guard, "")
    external_pack = lane == "native" and "    needs: inbox_qa_pack\n" in body
    if external_pack:
        pack_gate = (
            "    needs: inbox_qa_pack\n"
            "    if: ${{ !cancelled() && (needs.inbox_qa_pack.result == 'success' || "
            "needs.inbox_qa_pack.result == 'skipped') }}\n"
        )
        if body.count(pack_gate) != 1:
            raise ValueError("The canonical native pack dependency changed")
        body = body.replace(pack_gate, "")
    if re.search(r"(?m)^    (if|needs|uses|environment|permissions|continue-on-error):", body):
        raise ValueError(f"The canonical {job} job requires workflow dependencies or a separate policy")
    body, count = re.subn(r"(?m)^    runs-on: [^\n]+$", f"    runs-on: {runner}", body)
    if count != 1 or body.count("    steps:\n") != 1:
        raise ValueError(f"Expected one Linux runner and one step list in the {job} job")
    body = body.replace("    steps:\n", (
        "    steps:\n"
        "      - name: Verify the Depot sandbox architecture\n"
        f'        run: test "$(uname -m)" = "{machine}"\n'
    ), 1)
    cache_namespace = "depot-release" if release_version else "depot-review"
    body = re.sub(r"(?m)^          key: ", f"          key: {cache_namespace}-", body)
    env = re.search(r"(?m)^env:\n(?:^  [^\n]*\n)+", header)
    inputs = {
        "head": sha, "expected-head": sha, "arch": arch, "full": full,
        "capture-ui": capture_ui, "scoped": scoped, "development": development,
        "release-version": release_version, "profile": "release" if release_version else "debug",
        "mode": "full" if full else "pr", "target": target,
        "stream-gate": inbox_qa, "probe-all-models": probe_all_models,
        "pilot-cache-key": "", "pilot-cache-phase": "", "storage": storage,
        "queue": queue,
        # Depot renders routine checks only. Larger import runs require direct Actions dispatch.
        "csv-import-profile": "none",
        "pack-run-id": run_id,
        "backend-matrix": json.dumps([{
            "arch": arch, "runner": runner, "machine": machine, "target": target,
            "executable": executable,
        }], separators=(",", ":")),
    }

    def resolve(match):
        key = match[1]
        if key == "pack-run-attempt":
            return "github.run_attempt"
        if key not in inputs:
            raise ValueError(f"The canonical {job} job requires a new Depot input: {key}")
        return expression(inputs[key])

    content = (env[0] if env else "") + f"\njobs:\n  {job}:\n{body.rstrip()}\n"
    # Embed negated input guards in an expression before inserting JSON string
    # literals, so a single-quoted YAML scalar does not consume those quotes.
    content = re.sub(r"(?m)^( +if: )'(!inputs\.[a-z0-9-]+)'$", r"\1${{ \2 }}", content)
    content = re.sub(r"\binputs\.([a-z0-9-]+)\b", resolve, content)
    references = content.replace("secrets.GITHUB_TOKEN", "") if external_pack else content
    if re.search(r"\b(?:secrets|needs)\.", references):
        raise ValueError("Depot review cannot use caller secrets or job outputs")
    # The broker binds the attempt when it launches this definition. Failed-job
    # reruns can reuse the definition from a successful earlier attempt.
    content = re.sub(r"\bgithub\.run_id\b", lambda _: expression(run_id), content)
    return (
        f"name: Fleetworks Depot review {lane} {arch}\n"
        f"# GitHub Actions {run_id} {sha} {source_ref}\n"
        "on: workflow_dispatch\npermissions:\n  contents: read\n"
        + ("  actions: read\n" if external_pack else "") + "\n" + content
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lane", choices=LANES, required=True)
    parser.add_argument("--arch", choices=ARCHITECTURES, required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--source-ref", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--release-version", default="")
    for flag in ("full", "capture-ui", "scoped", "storage", "queue", "development",
                 "inbox-qa", "probe-all-models"):
        parser.add_argument(f"--{flag}", action="store_true")
    args = vars(parser.parse_args())
    output = args.pop("output")
    try:
        output.write_text(render(**args), encoding="utf-8")
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
