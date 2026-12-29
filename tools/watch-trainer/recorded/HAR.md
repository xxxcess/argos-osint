# Recorded public-page requests

Each entry in `har_sources.json` pins a GitHub file and SHA-256. Its creator and browser fields come from the archive's own capture metadata. The archives are examples or test fixtures. The repository READMEs describe the tools and formats. They do not certify untouched recordings or representative user behavior.

- [Haralyzer](https://github.com/haralyzer/haralyzer/tree/29ffe0d2e26dc97b2adaa329328beb228ba8c356/tests/data) includes a Firefox/Firebug CNN capture.
- [HAR Viewer](https://github.com/janodvarko/harviewer/tree/579969c6bb5537e0ddb358c6a273325eed16fe18/webapp/examples) includes a Firefox/Firebug softwareishard.com example.
- [sitespeed.io](https://github.com/sitespeedio/sitespeed.io/tree/0e9db23fb6b27cec04b7ae6ba09ed11063a86a1a/test/fixtures) provides Chrome and HeadlessChrome site captures.
- [Coach Core](https://github.com/sitespeedio/coach-core/tree/3a16bd8277165f0c78f6e403622085cd23c6a589/test/har/files) includes WebPageTest, Chrome and Firefox recordings. Its README explicitly describes picking individual pages where an archive contains several runs.

Run `python3 har_stream.py > requests.csv` with Python 3.11 or later. Expect SHA-256 `57397329e8f749cc8dc5642a0016d8857fc53f898112011388a3951e162f7539` on Linux. The adapter never contacts recorded sites and keeps no headers, cookies, bodies, raw paths or query strings. It uses separate, stable pseudonyms for recorded hostnames and exact URLs inside each page. Page-local names cannot be compared across streams.

There are 1,044 HTTP(S) request starts across 17 page groups, including repeat views. Sort by UTC start time within each page, breaking ties by original order. Reset Vigil at each page. The first-to-last start spans 56 to 12,034 ms per page. Status 0 denotes an unavailable HTTP response in a capture. These archives have no independently verified local file events, intent or security outcomes. Use them for realistic timing and replay consistency only.

## Native decision replay

Run from this directory after preparing the browser CSV. The companion Workstation study can also [record public retrieval events](../../dataset-scenarios/recognition/README.md) during its optional fetch. A URL present in the manifest supplies the file evidence. Downloaded data files get a digest, with no host inferred from their download origin.

```sh
python3 run.py --requests requests.csv --capture /tmp/fetch.jsonl --compare > results.jsonl
```

The default build reuses the native-history dependency resolver. For a measured run, pass `--deps` with the path to one compatible, optimized build's Rust dependency directory. The optional comparison requires Git history for the fixed #242 revision. Omit that flag for a candidate-only run. No recorded URL is contacted by the replay. Keep real device records local and use only consented, minimized data.

Each repeatable `--capture` must be a separate owner and session with one JSON object per line, in arrival order, up to 8,192 rows. Provide at_ms, kind and a session-local subject. Optional fields are host, sha256, duration_ms and reviewed_action. Use consistent pseudonyms within a session. Restrict this adapter to file and request evidence. No IP, device name, real file path, cookie, header or body is required. Reviewed actions are scored after inference. No reviewed label is inferred from an HTTP response, a previous policy or the observed host. A capture without reviewed actions cannot establish action accuracy.

The driver replays the distilled decision and evidence path with up to 2,048 prior arrivals. A new index is created per stream and pass. It separately measures missed index evidence, false index evidence, selected link checks without a preceding observed file, and agreement where explicit review labels exist. It warms once then times 20 passes, excluding ingestion, input cloning, persistence and UI. Hash hits always require the exact earlier row. Browser recordings have no file observations, so they are negative controls for unsupported suggestions. A repeated destination alone is insufficient to assert a file link. Source gaps and missing collection mean that absence of a file in the trace says nothing about what happened elsewhere.
