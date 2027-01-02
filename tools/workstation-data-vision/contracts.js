function contractChecks() {
    let checks = 0;
    function expect(ok, message) {
        if (!ok) throw Error(message);
        checks++;
    }
    const run = x => JSON.parse(dataVision(JSON.stringify(x)));
    const mix = makeCase("spatial", 7, 11);
    const first = run(mix);
    expect(first.length === 1 && first[0].method === "Spatial relationship", "missing split");
    expect(first[0].rows.every(i => i >= 192 && i < 384), "partition leakage");
    expect(JSON.stringify(first) === JSON.stringify(run(mix)), "unstable scan");
    expect(!run({columns:[[],[]]}).length, "empty input");
    expect(!run({columns:[mix.columns[0], Array(384).fill(2)]}).length, "constant");
    expect(!run({columns:[mix.columns[0], mix.columns[1].slice(1)]}).length, "misaligned");
    const time = makeCase("temporal", 1, 11);
    time.times = time.columns[0].map((_, i) => i);
    const temporal = r => run(r).find(s => s.method === "Temporal pattern");
    const before = temporal(time);
    expect(before && [4, 6].includes(before.rows.length), "missing motif");
    time.times.reverse();
    time.columns.forEach(c => c.reverse());
    expect(temporal(time).rows.every((v, i) => 383 - v === before.rows[i]), "rank ID mismatch");
    time.times[1] = time.times[0];
    expect(!temporal(time), "tied order");
    const group = makeCase("subgroup", 5, 11);
    expect(run(group).some(h => h.method === "Subgroup"), "subgroup reversal");
    group.groups = null;
    expect(!run(group).some(h => h.method === "Subgroup"), "missing group");
    const graph = makeCase("graph", 3, 11);
    graph.graph = true;
    expect(run(graph).every(v => v.method === "GraphSAGE"), "numeric ID analysis");
    for (const name of ["deepinsight", "igtd"]) {
        const layout = makeCase("layout", 7, 37);
        const res = layoutVision(name, layout.columns);
        expect(res.ranking.length === 8 && res.ranking.every(i => i >= 307), "training row returned");
        expect(res.rows.every(i => res.ranking.includes(i)), "unsupported example");
    }
    return checks;
}
