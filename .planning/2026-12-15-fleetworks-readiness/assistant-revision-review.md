# Assistant development review

## Saved explanations

At `85cfeb0c3feb1024dd8510aeaa67a8b29656987d` the Linux Embedded API passed 83 Assistant tests. They cover stored findings and breakdowns, conflicts in possible identities, coverage, application of cutoffs, typed Vigil history gaps and rejection of cross-source facts. The Studio selection receipt supplies an eligible set and counts of plans accepted and scores above threshold. It cannot identify the reason for each rejected candidate. AST-1 remains open.

```bash
ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-osint-api --no-default-features --features embedded --lib inbox_qa -- --test-threads=2
```

Local log SHA-256 `95454c68183deee290d87f7eaa0ba648386b76d12e3bdf1a42a5763d711705df`

## Changing dataset revision

At `d0e3d3999590ccd7cd64812b62776b011dfb8093` the Linux desktop passed 75 Assistant tests. The new Rune test changes the profile revision and published job while retaining the finding identifier. At 640×480 and 1280×800, it switches during a running request both with and without a provisional draft. The previous response stays out of the new thread and its accessibility tree when a late completion arrives. The selected source remains the new publication.

The desktop fixtures also cover missing worker diagnostics, disabled generation and revocation of a saved source during a request. They use injected events. The independent storage replay on PR #162 exercises 30 cancellation and retry cases with real leases. Repeat both on one integrated revision before scoring AST-3. Test offline recovery and mid-generation revocation through the packaged worker for AST-5.

```bash
cargo test --locked -p fleetworks-desktop --lib inbox_qa:: -- --test-threads=2
```

Local log SHA-256 `58fe4a8f8b7945489a2793e4ffaea2d437a1b3afe2ab6e2e924d3205918e98d2`
