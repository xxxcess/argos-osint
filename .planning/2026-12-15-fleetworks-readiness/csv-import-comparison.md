# ING-4 · CSV write size experiment

**Decision** — keep 128 rows per write. The 256-row trial missed the throughput and interaction targets. Its results apply to the experimental revision only. The integrated development assessment stays at its previous revision.

| Same-host metric | Nightly · 128 rows | Experiment · 256 rows | Limit |
|---|---:|---:|---:|
| Median 1 GiB import duration | 942.773 s | 882.410 s | Throughput gain ≥15% |
| Maximum sampled RSS | 194,445,312 B | 204,345,344 B | Increase ≤10% |
| Worst per-run dataset-list p95 | 78.977 ms | 118.405 ms | Increase ≤20% |

The [resource test](../../docs/wiki/code/dataset-analysis.md) ran on one Linux x86-64 development host with Rust 1.95, locked Embedded dependencies, debug symbols and incremental compilation disabled, and test optimization level zero for argos-osint-core. The Nightly test received the same dataset-list probe. The fixture had 2,304,166 rows. Both binaries verified the file digest during import. The expected fixture hash below was computed separately. These logs predate the addition of the printed fixture digest.

One 8 MiB pilot series preceded the measured pairs. The six 1 GiB runs used fresh directories in candidate–baseline, baseline–candidate, candidate–baseline order. The first candidate overlapped local integration checks, so shared host load may have affected the worst latency. Even dropping that latency observation cannot change the measured median throughput shortfall. The dataset-list probe includes scheduler delay. It does not measure rendering. No sealed evidence or score credit follows from this development experiment.

## Measurements and SHA-256 digests

```json
{
  "expected_fixture_sha256": "b0f69f0c928617abe40fbd1e4435808f8da7ba6594cd26142c6e2e4fd80609c6",
  "baseline": {
    "source_revision": "1ad266162ed77597ac8ef3e1fa0a1ba170afb47c",
    "binary_sha256": "0e93f433f05063cf7e5877bb762a9459e31cb223ebe1f1bd29ada89818436314",
    "runs": [
      {
        "bytes": 1073741824,
        "rows": 2304166,
        "elapsed_ms": 950793,
        "rss_before_bytes": 140754944,
        "sampled_peak_rss_bytes": 194445312,
        "interactive_p95_us": 78977,
        "probes": 3725,
        "log_sha256": "db091b503db83ffdef41f1d4f9665b2bbd4bae6b4eb18ca37470f04aa3dd1913",
        "trial": 1
      },
      {
        "bytes": 1073741824,
        "rows": 2304166,
        "elapsed_ms": 936763,
        "rss_before_bytes": 140439552,
        "sampled_peak_rss_bytes": 193114112,
        "interactive_p95_us": 74255,
        "probes": 3676,
        "log_sha256": "e13848650cf4d1a98d6c234277eae16a82af0ac10e739759993ae869b9adf250",
        "trial": 2
      },
      {
        "bytes": 1073741824,
        "rows": 2304166,
        "elapsed_ms": 942773,
        "rss_before_bytes": 139849728,
        "sampled_peak_rss_bytes": 194179072,
        "interactive_p95_us": 76214,
        "probes": 3692,
        "log_sha256": "eec24a0d4aa6039538c137c21301779e2c3b6dfb68c815104b53156e9ea0cd77",
        "trial": 3
      }
    ],
    "median_ms": 942773,
    "median_mib_per_second": 1.0861575373923522,
    "max_peak_bytes": 194445312,
    "worst_p95_us": 78977
  },
  "candidate": {
    "source_revision": "93f2f90adb6b80997b326fe757786085d9516051",
    "binary_sha256": "62b25232e55cdacc9012b8dc5e8a70ee5c8f0e7f84ede1197a461ec8b69abd85",
    "runs": [
      {
        "bytes": 1073741824,
        "rows": 2304166,
        "elapsed_ms": 924682,
        "rss_before_bytes": 147054592,
        "sampled_peak_rss_bytes": 204345344,
        "interactive_p95_us": 118405,
        "probes": 3462,
        "log_sha256": "6486d700213d39f206216b7d9beb34b4df3a52c5b65449d03b83c8dad2c17146",
        "trial": 1
      },
      {
        "bytes": 1073741824,
        "rows": 2304166,
        "elapsed_ms": 882410,
        "rss_before_bytes": 141529088,
        "sampled_peak_rss_bytes": 198758400,
        "interactive_p95_us": 79416,
        "probes": 3384,
        "log_sha256": "7bf81e40750e8d0e484bc5b781a8170d7b3e295dbfdc954eb73bf3b1602b61c7",
        "trial": 2
      },
      {
        "bytes": 1073741824,
        "rows": 2304166,
        "elapsed_ms": 881452,
        "rss_before_bytes": 141471744,
        "sampled_peak_rss_bytes": 203399168,
        "interactive_p95_us": 89596,
        "probes": 3368,
        "log_sha256": "6b219a7ab0ba2b072fc36e1ddc2ad020b748f3a4d0a395ca3857687a070178de",
        "trial": 3
      }
    ],
    "median_ms": 882410,
    "median_mib_per_second": 1.1604582903638898,
    "max_peak_bytes": 204345344,
    "worst_p95_us": 118405
  },
  "development_within_limits": {
    "throughput": false,
    "rss": true,
    "interactive": false
  }
}
```
