# Assistant interruption evidence

## Scope

The Linux x86_64 development run used the Embedded datastore, registered workstation credentials created by the test fixture, and real delivery leases. The test supplies worker replies. It measures storage and authorization behavior without running a packaged generator.

The tested tree was `ad858438fd3f2cf32c102a75acca77cbf78d788c`, reconstructed from `55dc068694a9f87c691574bfc2041ea932e219bd` plus this change's three Rust test files. This test patch was applied to the earlier PR owning the history authorization change. Rerun on the integrated candidate before recording any pass. The ledger and scoring validator are unchanged.

## AST-3 and AST-5

All 30 cases passed in 97.18 seconds. The matrix covers five source threads (gateway, datastore, jobs, actor catalog, actor search), two cancellation points (before text and with a stored provisional draft), and three stale delivery times (before retry, during retry and after completion).

Each case verified that the canceled turn retained no reply or draft, a late draft and answer were refused, a duplicate completion was rejected, and exactly one answer with the expected source finding survived reopening. A different thread remained empty. Disabling the Assistant during a subsequent leased request denied access. Re-enabling it changed the history generation and rejected the previous lease and transcript.

The saved-thread restart test and all four workstation Assistant integration tests passed. Two previous assertions expected an empty result for a source thread that no longer existed. Both now require access denial until an explicit reopen and check that the reopened history is empty.

Remaining checks include switching the underlying dataset revision during generation, packaged worker and UI behavior, and offline and missing-pack recovery. These cases use a change of Assistant history generation, which is distinct from changing the dataset revision.

## Reproduction

Run from the repository root with the pinned toolchain and Linux Embedded prerequisites.

```bash
export ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1
cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-osint-core --no-default-features --features embedded --test storage_contracts qa_interrupted -- --nocapture
cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-osint-core --no-default-features --features embedded --test storage_contracts qa_saved_thread_outlives -- --nocapture
cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-osint-core --no-default-features --features embedded --test storage_workstation_activity qa_ -- --nocapture
```

Local log SHA-256 values in command order

- `e3c57c45e697d8a3d7979126b965eec6658c05fa21663ed55737fa007c2eb801`
- `8ac05d8969da82faaa2c6edef1f7eaf1909360c4c8b154d6c57f2e478494edce`
- `047a3871dedb2016579dfadec1f60bc367e7fa78d1616744e572845996337a79`
