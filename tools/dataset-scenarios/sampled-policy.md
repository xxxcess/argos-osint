# Dataset Studio sampled policy lifecycle

The **Dataset scenario qualification** workflow writes a versioned artifact for
each run. A successful run can report a rejected model. Check `qualified` in
`qualification.json`. Only a qualified run produces `candidate.json`. Neither
a workflow run nor merging code installs weights on a workstation.

## Train and verify offline

Use the repository toolchain, Python 3.12 and NumPy 2.3.5. From the repository
root, choose a fresh working directory. The two commands take several minutes.

```sh
python3 scripts/agent_cargo.py build --locked --release -p bbk-trainer
trainer=target/agents/release/bbk-trainer
work=$(mktemp -d)
python3 -B tools/dataset-scenarios/encode_policy.py --trainer "$trainer" \
  --output "$work/cases.jsonl" --workers 4
OPENBLAS_NUM_THREADS=1 python3 -B tools/dataset-scenarios/train_policy.py \
  --trainer "$trainer" --cases "$work/cases.jsonl" --out "$work/policy"
```

- The encoder regenerates all 100,000 synthetic schemas. Each retains its
  original split. Row counts are clamped to 257–4,097 for this exercise so
  every case takes the sampled route and each worker handles one bounded table.
  The normal CSV generator still supports larger stress tests.
- Rust profiles the values, proposes validated fields and runs the actual
  analysis, verification and publication stages offline. The Python grader
  requires a verified output on the intended roles. A weekly comparison also
  needs adjacent periods with at least two rows each. A link review needs
  repeated pairs in the key. Labels measure support for these two investigations,
  not the correctness of every numeric output or a person's identity.
- A case can produce zero, one or two proposals. Only proposed examples in
  the 80,000 training cases contribute gradients. A missing proposal counts
  as a deferral during evaluation. Names, seeds, questions, answer keys and
  split identifiers are excluded from model features.
- The scorer uses 400 deterministic Adam updates with 2,048 examples per step.
  The 10,000 calibration cases set the cutoff above the highest negative
  example with a 0.5 logit margin and a minimum cutoff of 1. Weights and cutoff
  are frozen in `research.json` before the 10,000 test cases are scored.
- Promotion requires no unsupported choices, ten or more useful choices per
  lens, at least 70% coverage of cases with a useful proposal, a cutoff at
  most 20 and both positive and negative probes for each lens. Rust verifies
  inference parity and replays the test partition against the recorded corpus
  SHA-256 and decision counts before the candidate is published.
- Run the [reserved real evaluation](../dataset-evaluation/sampled-evaluation.md)
  separately. Reviewing its results never changes the weights or cutoff.

## Install or recover on an Embedded workstation

Keep the compiled model as the default until a candidate has been reviewed.
Obtain the expected `candidate_sha256` from the trusted qualification report
for that revision. A digest identifies the reviewed bytes. It does not
authenticate an untrusted publisher. Set `state` to the existing private
Embedded state root and `policy` to the extracted artifact directory.

```sh
python3 scripts/fleetworks_policy.py --state-root "$state" install "$policy/candidate.json" \
  --trainer "$trainer" --sha256 "$expected_sha256"
python3 scripts/fleetworks_policy.py --state-root "$state" status
```

The CLI validates the candidate using the Rust loader, stores a digest-named
file in `models/sampled`, then atomically replaces `registry.json`. Status
reports the selection on disk. Restart Embedded to load it. After profiling
a CSV with more than 256 records, choose **Start exploration**. **Run details
→ Policy** shows `deep-sets-sample-v1:<digest>` for a learned choice.
A rule or finding can also select the investigation. A malformed sampled
installation falls back to the bundled weights. An invalid separate
`models/analysis-deep-sets.json` override disables learned ranking.

Use one recovery command, then restart Embedded. Rollback swaps the active
and previous IDs. Bundled restores both pointers to the packaged default.

```sh
python3 scripts/fleetworks_policy.py --state-root "$state" rollback
python3 scripts/fleetworks_policy.py --state-root "$state" bundled
```

This registry manages sampled Dataset Studio weights. BBK checkpoints,
the complete-profile override and Assistant packs retain their own loaders.
