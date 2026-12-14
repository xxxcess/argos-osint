# Evaluate sampled exploration on real CSVs

Use this offline comparison **once the candidate, threshold and evaluation protocol
are frozen**. The [reserved collection](README.md) stays isolated from fitting,
threshold selection, scenario authoring and model selection. No policy is installed
or changed by this command.

Run from the repository root with Python 3.11 or newer and the matching Rust trainer.

```sh
python3 -B tools/dataset-evaluation/compare_sampled.py \
  --trainer target/agents/debug/bbk-trainer \
  --candidate .agent-scratch/sample/candidate.json
```

The default baseline is the repository's bundled `analysis-sampled.json`. Supply
`--baseline PATH` to pin an earlier release. Save the JSON report alongside the
Git revision and run ID. Record failures as failures, including missing replies.
Keep these results out of future model inputs.

Each frozen policy sees the same seven complete CSV tables (4,500 total rows) in
separate processes. The 168-row seismic table uses the complete-profile path and
is excluded. Only the fields, source records in file order and a numeric request ID
go to `evaluate-sampled`. No question, answer, catalog name or expected action is
provided. Each table has a budget of one independent sampled decision. The report
records manifest, input, executable and checkpoint hashes and the selected fields.
A changed decision includes any change in lens, fields or verification status.

- **Verified** counts selected analyses supported by the Rust verifier.
- **Unverified** counts decisions failing verification.
- **Abstain** counts tables without a sampled selection, including those lacking
  eligible candidates. This comparison measures selection before fallback rules.

These are coverage and verification counts. They cannot establish whether the
best analysis was chosen, whether two records refer to the same entity, or how
many of the separate 17 factual questions were answered correctly. A policy
that abstains on every table has zero verified analyses even if it has zero
unverified decisions.

For a withheld candidate, pass `--research --candidate PATH/research.json`
with the matching `qualification.json` alongside it. This uses the frozen NumPy
scorer offline on the Rust proposals and checks the file hash and cutoff.
The report identifies the runtime. The Embedded loader cannot activate this
research file. Keep the app's bundled policy in place when qualification fails.
