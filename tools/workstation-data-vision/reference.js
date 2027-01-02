// Numerical controls for complete, finite, varying synthetic columns.
// Source revision 37a7986c5201723a6381448e1f31cdb834a746dc in core/src/analysis.
// Times exclude I/O, parsing, shared partition order, rendering and provenance.
function correlation(x, y) {
    const a = VisionMap.standard(x), b = VisionMap.standard(y);
    return a && b ? a.reduce((s, v, i) => s + v * b[i], 0) / a.length : 0;
}

function pulse(x) {
    // history.rs, equal cadence. Both backtest windows must win.
    let worst = 0, start = Math.floor(.6 * x.length);
    let sum = x.slice(0, start).reduce((s, v) => s + v, 0);
    for (const end of [Math.floor(.8 * x.length), x.length]) {
        let last = 0, mean = 0;
        for (let i = start; i < end; i++) {
            last += Math.abs(x[i] - x[i - 1]);
            mean += Math.abs(x[i] - sum / i);
            sum += x[i];
        }
        worst = Math.max(worst, mean ? last / mean : Infinity);
        start = end;
    }
    return worst < .95;
}

function previewReach(columns) {
    // relations.rs Index, PreviewGraph and four-hop BFS, count only.
    const buckets = new Map();
    columns.forEach((field, k) => field.forEach((v, i) => {
        const key = k + "/" + v;
        if (!buckets.has(key)) buckets.set(key, []);
        buckets.get(key).push(i);
    }));
    const top = [...buckets].filter(e => e[1].length > 1).sort((a, b) =>
        b[1].length - a[1].length || (a[0] < b[0] ? -1 : 1)).slice(0, 6);
    const graph = new Map();
    let root, edges = 0;
    for (const [label, ids] of top) {
        if (graph.size >= 23 || edges === 24) break;
        graph.set(label, []);
        for (const i of ids.slice(0, 6)) {
            if (!graph.has(i) && graph.size === 24) continue;
            if (root === undefined) root = i;
            if (!graph.has(i)) graph.set(i, []);
            graph.get(label).push(i);
            graph.get(i).push(label);
            if (++edges === 24) break;
        }
    }
    if (root === undefined) return 0;
    const seen = new Set([root]);
    for (let step = 0; step < 4; step++) {
        for (const v of [...seen]) for (const w of graph.get(v)) seen.add(w);
    }
    return seen.size;
}

function meanRange(x, groups) {
    // Observable from Ensemble's group table, which does not issue an alert.
    const sums = new Map();
    for (let i = 0; i < x.length; i++) {
        const s = sums.get(groups[i]) || [0, 0];
        s[0] += x[i]; s[1]++;
        sums.set(groups[i], s);
    }
    const means = [...sums.values()].map(([sum, n]) => sum / n);
    return Math.max(...means) - Math.min(...means);
}

// Port of learned_sentinel.rs on the common six-field, complete-row panel.
// Rows are generated in partition order. Fit/calibration/review are disjoint.
function sentinel(columns) {
    const n = columns[0].length, d = columns.length;
    const fit = Math.floor(.6 * n), review = fit + Math.floor((n - fit) / 2);
    const quantile = (a, p) => a[Math.floor((a.length - 1) * p)];
    const z = columns.map(col => {
        const data = col.slice(0, fit).sort((a, b) => a - b);
        const median = quantile(data, .5), scale = quantile(data, .75) - quantile(data, .25);
        return col.map(x => (x - median) / scale);
    });
    const clip = (v, b) => Math.max(-b, Math.min(b, v));
    let seed = 0x53454e54494e454cn;
    const init = () => {
        seed = BigInt.asUintN(64, 6364136223846793005n * seed + 1442695040888963407n);
        return (Number(seed >> 32n) / 4294967295 - .5) * .8;
    };
    const enc = 2 * (d + 1), w = new Float64Array(enc + d * 3);
    for (let j = 0; j < 2; j++) for (let i = 0; i < d; i++) w[j * (d + 1) + i] = init();
    for (let i = 0; i < d; i++) for (let j = 0; j < 2; j++) w[enc + i * 3 + j] = init();
    const g = w.slice(), a = [0, 0], h = [0, 0], dh = [0, 0], u = new Float64Array(d);
    function error(row, train) {
        for (let i = 0; i < d; i++) u[i] = clip(z[i][row], 8);
        for (let j = 0; j < 2; j++) {
            let sum = 0;
            const start = j * (d + 1);
            for (let i = 0; i < d; i++) sum += w[start + i] * u[i];
            a[j] = sum + w[start + d];
            h[j] = a[j] / (1 + Math.abs(a[j]));
            dh[j] = 0;
        }
        let loss = 0;
        for (let i = 0; i < d; i++) {
            const k = enc + i * 3;
            const e = w[k] * h[0] + w[k + 1] * h[1] + w[k + 2] - (train ? u[i] : z[i][row]);
            loss += e * e;
            if (train) {
                g[k + 2] += e;
                for (let j = 0; j < 2; j++) { g[k + j] += e * h[j]; dh[j] += e * w[k + j]; }
            }
        }
        if (train) for (let j = 0; j < 2; j++) {
            const delta = dh[j] / (1 + Math.abs(a[j])) ** 2, start = j * (d + 1);
            for (let i = 0; i < d; i++) g[start + i] += delta * u[i];
            g[start + d] += delta;
        }
        return loss / d;
    }
    for (let step = 0; step < 384; step++) {
        g.fill(0);
        for (let b = 0; b < 32; b++) error((step * 32 + b) % fit, true);
        for (let i = 0; i < w.length; i++) w[i] -= .025 * clip(g[i] / 32, 4);
    }
    const errors = [], base = [];
    for (let i = fit; i < review; i++) {
        errors.push(error(i, false));
        base.push(z.reduce((s, a) => s + a[i] ** 2, 0) / d);
    }
    for (const q of [errors, base]) q.sort((a, b) => a - b);
    if (quantile(errors, .5) >= .8 * quantile(base, .5)) return null;
    const high = quantile(errors, .75);
    const threshold = Math.max(.0025, 1.25 * Math.max(...errors),
        high + 3 * (high - quantile(errors, .25)));
    const hits = [];
    for (let i = review; i < n; i++) {
        const v = error(i, false);
        if (v > threshold) hits.push({i, v});
    }
    return {rows:hits.sort((a, b) => b.v - a.v).slice(0, 8).map(s => s.i)};
}
