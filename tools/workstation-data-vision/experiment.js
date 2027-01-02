// One paired decision per table. Controls retain the thresholds on their
// original tasks. Novel graph/group decisions use separate null calibration.
const panels = {
    spatial: ["spectrum", "density", "scag", "masked", "scatter", "spatialCheck"],
    temporal: ["pulse", "minirocket", "matrix", "temporalCheck"],
    graph: ["nexus", "graphsage"],
    subgroup: ["ensemble", "emm"],
    layout: ["sentinel", "rawGrid", "allFields", "deepinsight", "igtd"]
};
function calibrate(track) {
    if (track !== "graph" && track !== "subgroup") return 0;
    const scores = Array.from({length:100}, (_, j) => {
        const {columns:c, groups:g} = makeCase(track, 2 * j, 9127);
        return track === "graph" ? previewReach(c) : meanRange(c[1], g);
    });
    return scores.sort((a, b) => a - b)[94];
}

function evaluateMethod(method, c, groups, cut) {
    const [x, y] = c;
    if (method === "spectrum") return Math.abs(correlation(x,y)) >= .6;
    if (method === "temporalCheck") return !!temporalVision(x);
    if (method === "pulse") return pulse(x);
    if (method === "nexus") return previewReach(c) > cut;
    if (method === "ensemble") return meanRange(y, groups) > cut;
    if (method === "sentinel") return sentinel(c)?.rows || [];
    if (panels.layout.includes(method)) return layoutVision(method, c)?.rows || [];
    if (method === "spatialCheck") return JSON.parse(dataVision(JSON.stringify({columns:c}))).length > 0;
    if (spatialMethods.includes(method)) return spatialVision(method,x,y)?.score > 0;
    const hit = otherVision(method,x,y,groups);
    return Boolean(hit && hit.score > otherCut(method));
}

function evaluate(track, method, perClass, clock, stress = false) {
    const make = stress ? challenge : makeCase;
    const control = panels[track][0], cut = calibrate(track);
    const panel = [11, 37, 89].flatMap(seed => Array.from({length:perClass * 2},
        (_, j) => make(track, j, seed)));
    const apply = (m, item) => evaluateMethod(m, item.columns, item.groups, cut);
    const positive = result => Array.isArray(result) ? result.length > 0 : result;
    const caught = (item, result) => item.positive &&
        (Array.isArray(result) ? result.includes(item.row) : result);
    const reference = panel.map(data => apply(control, data));
    let tp = 0, fp = 0, fn = 0, tn = 0, gained = 0, lost = 0, unseen = 0, unseenN = 0;
    let located = 0, citations = 0;
    const times = [];
    for (const c of panel.slice(0, 10)) apply(method, c);
    const begin = clock();
    for (const [i, data] of panel.entries()) {
        const start = clock(), result = apply(method, data);
        times.push(clock() - start);
        const yes = positive(result);
        if (data.positive) {
            if (yes) tp++; else fn++;
            if (caught(data, result) && !caught(data, reference[i])) gained++;
            if (!caught(data, result) && caught(data, reference[i])) lost++;
            if (data.kind > 5) { unseenN++; if (yes) unseen++; }
            if (data.row !== null && caught(data, result)) located++;
        } else if (yes) fp++; else tn++;
        if (Array.isArray(result)) citations += result.length;
    }
    const averageMs = (clock() - begin) / panel.length;
    times.sort((a, b) => a - b);
    return {track, method, stress, n:panel.length, tp, fp, tn, fn, accuracy:(tp+tn)/panel.length,
        recall:tp/(tp+fn), gained, lost, unseen, unseenN, located, citations,
        averageMs, p95Ms:times[Math.ceil(.95 * panel.length) - 1], cut};
}
