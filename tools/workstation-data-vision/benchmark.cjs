"use strict";
const {spawnSync} = require("node:child_process");
const {bundle, read, run} = require("./shared.cjs");
const api = run([...bundle, "fixtures.js", "reference.js", "experiment.js", "probe.js", "contracts.js"],
    "({panels, evaluate, transfer, contractChecks})");
if (process.argv[2] === "--one") {
    const [track, method] = process.argv.slice(3);
    if (!api.panels[track]?.includes(method)) throw Error("unknown method");
    const result = [false, true].map(stress => api.evaluate(track, method, 28,
        () => Number(process.hrtime.bigint()) / 1e6, stress));
    for (const row of result) row.peakProcessKiB = process.resourceUsage().maxRSS;
    console.log(JSON.stringify(result));
} else {
    const checks = api.contractChecks();
    const results = [];
    for (const [track, methods] of Object.entries(api.panels)) {
        for (const method of methods) {
            const job = spawnSync(process.execPath, [__filename, "--one", track, method],
                {encoding:"utf8", timeout:120000});
            if (job.status !== 0) throw Error(job.stderr || String(job.error));
            results.push(...JSON.parse(job.stdout));
        }
    }
    const penguins = api.transfer(read("../dataset-evaluation/snapshots/penguins.csv"));
    console.log(JSON.stringify({node:process.version, platform:process.platform,
        arch:process.arch, checks, results, penguins}, null, 2));
}
