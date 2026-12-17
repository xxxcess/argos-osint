# Follow-up verification

Linux x86_64 development build [f12d48c5](https://github.com/xxxcess/argos-osint/commit/f12d48c5be179c59172d98ccf2928d018156a61d). These checks cover a different revision from the [dashboard](work.md). They earn no points on that dashboard. Re-run on the final integrated candidate before recording a pass.

## ING-2 · Independent parser

The valid imports matched the independent parser on all persisted rows and both content digests. Both malformed imports published zero datasets. The import error matched the physical start line of the rejected record.

## EVD-2 · Saved figures

The registered Embedded companion checkpointed, restarted and reopened 30 distinct saved briefs. The audit checked 170 charts and graphs against input CSVs across three lenses. [Protocol and limits](saved-figure-audit.md). These are generated development cases.

## Reproduction

Use the locked workspace with Embedded required and sufficient scratch space. The core test binary was built with the test package override shown below. The companion used the same override.

```sh
export ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --config 'profile.test.package.argos-osint-core.opt-level=0' --locked -p argos-osint-core --no-default-features --features embedded --lib -- csv_independent_parser_comparison --ignored --nocapture
cargo test --config 'profile.test.package.argos-osint-core.opt-level=0' --locked -p argos-api-host --no-default-features --features embedded --test dataset_studio -- mixed_briefs::audit_thirty_mixed_saved_briefs --exact --ignored --nocapture
```

## Receipts

```
Revision f12d48c5be179c59172d98ccf2928d018156a61d
Core test SHA-256 965e93131990a0ffd2b7265ef53058a4dcc6707fe78ba513d485d7b7dc39c431
Companion SHA-256 7b5e2fdeb6d1fa05e23a824655036e70029a63f52ff28c5c906c9b735f01f5e6
Studio test SHA-256 76b51781d1a21614aa27023701ce2a75e08bd11d9be470ff85c02eddb642982b

parser log SHA-256 0f9a6e60c7bc1a0d67f19c58087ce2b4703963addb197347fabd672ac3309681
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished rejected_lines=[21799]
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead rejected_lines=[]
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished rejected_lines=[223202]
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e rejected_lines=[]
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1163 filtered out; finished in 266.50s

briefs log SHA-256 3ad269e9682192618cd77f6afb84743c778455d89757cad06c580f9839a43c49
EVD-2 briefs=30 charts_and_graphs=170 exact_counts=true table_abs_tolerance=0.000500001 chart_abs_tolerance=0.000000001
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 45.99s
```
