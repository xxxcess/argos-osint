# Uncoached study procedure

Use this procedure for VAL-4 after the release candidate and the enrollment list are frozen. The independent evaluator runs the checker on a private machine. Keep all participant records, free text, source material and labels outside the repository and CI. Use a random token per person unrelated to their name, account or device.

## Before the study

Record the Git revision and the SHA-256 of each downloaded candidate archive. Check these against the signed release inventory. Use the release JSON output of `scripts/fleetworks_candidate.py verify-native-set` directly, or store the following fields in a private candidate JSON file. Replace the placeholders with full lowercase hexadecimal digests.

```json
{
  "revision": "<40 hex characters>",
  "packages": {
    "x86_64-unknown-linux-gnu": "<64 hex characters>",
    "x86_64-apple-darwin": "<64 hex characters>",
    "aarch64-apple-darwin": "<64 hex characters>"
  }
}
```

Enroll ten people on Linux and ten on macOS. Cover both Mac architectures and preserve each person's first attempt on each journey. Assign the correct publication and observation references in the evaluator's private answer key. Keep task instructions neutral. Do not demonstrate the navigation or coach participants during the attempt.

## Tasks and scoring

1. **A — unfamiliar data.** Install the app, authorize a disposable folder and import a CSV. Inspect field roles, sample and coverage. Decide whether to investigate, compare the calculation with the original records, publish, follow citations and ask for an explanation. Restart and reopen the exact result. Include a late change, ambiguous identity, correct abstention, interrupted job, revoked access and explicit manual choice.
2. **B — Vigil.** Begin with monitoring off. Opt in to a disposable folder and permitted observations. Exercise benign changes and overlapping jobs. Inspect scope, gaps and source, review a saved observation, stop, restart and reopen the original history. Repeat with network visibility absent and after access is revoked. Confirm that gaps remain visible.

Use one outcome per journey. Record an abandoned attempt as `abandoned` even if a later attempt succeeds. Count a coached completion as `assisted`. Otherwise record `wrong_result` for a mismatch, `not_reopened` for an incomplete restart or reopen, and `reopened` only for unassisted completion with the correct original result. Retain assisted follow-ups separately. Triage disclosure, data loss, false claims and other critical or high defects separately even when the success threshold is met.

Create a private study JSON with the same revision and an array of 20 participant records. The following illustrates the shape of one record and does not constitute a study.

```json
{
  "revision": "<40 hex characters>",
  "participants": [
    {
      "token": "<random enrollment token>",
      "target": "x86_64-unknown-linux-gnu",
      "package_sha256": "<64 hex characters>",
      "A": "not_reopened",
      "B": "abandoned"
    }
  ]
}
```

## Aggregate review

Run from this directory with the files in a private location.

```sh
python3 -B study.py "$PRIVATE/candidate.json" "$PRIVATE/study.json" > "$PRIVATE/aggregate.json"
```

Exit 2 indicates invalid inputs. Exit 1 indicates at least one journey and OS family below 9 of 10. Exit 0 means all four groups met the numerical threshold. The checker cannot authenticate the enrollment, qualification of reviewers, package origin or actual events. Independently reconcile counts to the original roster, including dropouts. Review the aggregate before sharing. Attach the reviewed aggregate, UTC date, reviewer, hardware, OS, model and fixture hashes and immutable report reference to the candidate evidence. The command never changes the readiness ledger.
