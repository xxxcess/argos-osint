# Fleetworks release model policy

Release builds ship compact Studio and Vigil policies. Keep the full checkpoints
in source control for internal research and teacher comparisons. Cargo selects
the students at build time for the release profile. Debug builds use teachers
by default. Set FLEETWORKS_TEST_DISTILLED=1 to exercise students in debug builds.
Explicit user-installed Studio overrides remain supported.

Every Venture and Fleetworks release regenerates the Studio and Vigil policies and checks
them against reviewed, committed bytes before packaging. CI records SHA-256
digests and checkpoint sizes in models.json. A failed comparison blocks the
release. No teacher is substituted. A pass establishes fixture coverage only.

With Python 3.12 and numpy==2.3.5 run from the repository root

    python -B scripts/fleetworks_distill.py --refresh
    python -B scripts/fleetworks_distill.py --report /tmp/models.json

The compressed Studio inputs are synthetic JSONL from bbk-trainer
dataset-fixtures and sampled-fixtures at 672dc55. The checksums cover the
uncompressed data. Fit active units only on train. Retain all capabilities
represented in held-out complete and sampled candidates. For a new teacher,
review the active mask, update the pinned lineage and dimensions in the exporter
and Rust loaders, and regenerate the students together. Reject any discarded
nonzero contributions on held-out cases. Vigil trains from the bundled GRU
and labeled scenarios and checks every action is represented and eligible
and that exact-match accuracy is at least the teacher's on both panels.

Standalone BBK Classic supports the local planner and a compact per-unit neural
controller. The full BBK network remains a research input. Keep its training
and held-out responses in tools/bbk-trainer/neural/classic-v1.json.gz. To
refresh those responses, supply the trusted checkpoint, training JSONL,
held-out JSONL and student path to distill_classic.py with --export. BBK
neural CI and the native release pipelines refit from these responses and
verify the embedded JSON against the refit and the reference decisions.
The separately installed MoE pack remains outside the standalone app. The Assistant worker and its pinned language model follow
their existing packaging contract. The worker does not supply labels for these students.
A new shipped learned capability needs its own exporter, replay and qualification
before being added to the release inventory.
