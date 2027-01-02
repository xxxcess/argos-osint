// Workstation Data Vision. Inputs are scoped numeric vectors, never rendered charts.
// All row references index the caller's arrays. Time requires an ordered, regular series.
// The cutoffs are review heuristics, not confidence estimates or significance tests.
function otherCut(method) {
    switch (method) {
        case 'minirocket': return 0.085;
        case 'matrix': return 0.92;
        case 'graphsage': return 0.90;
        case 'emm': return 0.80;
        default: return Infinity;
    }
}

var otherVision = (function () {
    function shuffled(values, seed) {
        const result = values.slice();
        for (let i = result.length - 1; i > 0; i--) {
            seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
            const j = Math.floor(seed / 4294967296 * (i + 1));
            const tmp = result[i];
            result[i] = result[j];
            result[j] = tmp;
        }
        return result;
    }

    function unit(values, centered) {
        let mean = 0;
        if (centered) {
            let varying = false;
            for (const v of values) {
                mean += v;
                varying = varying || v !== values[0];
            }
            if (!varying) return null;
            mean /= values.length;
        }
        const z = new Float64Array(values.length);
        let sum = 0;
        for (let i = 0; i < z.length; i++) {
            z[i] = values[i] - mean;
            sum += z[i] * z[i];
        }
        if (!(sum > 0) || !Number.isFinite(sum)) return null;
        const scale = 1 / Math.sqrt(sum);
        for (let i = 0; i < z.length; i++) z[i] *= scale;
        return z;
    }

    function dot(a, b) {
        let sum = 0;
        for (let i = 0; i < a.length; i++) sum += a[i] * b[i];
        return Math.max(-1, Math.min(1, sum));
    }

    // MiniROCKET (Dempster et al., 2021), bounded PPV transform.
    // Use all 84 length-nine kernels with three +2 weights and six -1 weights.
    // Fit one quantile per kernel and dilation on block one. Its ordered vs
    // permutation PPV contrast defines the linear filter used on later blocks.
    function rocket(x) {
        const width = Math.min(192, Math.floor(x.length / 3));
        const starts = [0, Math.floor((x.length - width) / 2), x.length - width];
        const blocks = [];
        for (const start of starts) {
            const z = unit(x.slice(start, start + width), true);
            if (!z) return null;
            blocks.push(z, shuffled(z, start + 1729), shuffled(z, start + 10087));
        }
        let first = 0, second = 0, count = 0;
        const contrasts = new Float64Array(3);
        for (const d of [1, 2, 4]) {
            if (width < 16 * d) break;
            const n = width - 8 * d;
            const bases = blocks.map(z => {
                const base = new Float64Array(n);
                for (let i = 0; i < n; i++) {
                    for (let k = 0; k < 9; k++) base[i] -= z[i + d * k];
                }
                return base;
            });
            const conv = new Float64Array(n);
            for (let a = 0; a < 7; a++) {
                for (let b = a + 1; b < 8; b++) {
                    for (let c = b + 1; c < 9; c++) {
                        const q = (++count * 0.6180339887498949) % 1;
                        let bias = 0;
                        contrasts.fill(0);
                        for (let j = 0; j < blocks.length; j++) {
                            const z = blocks[j], base = bases[j];
                            for (let i = 0; i < n; i++) {
                                conv[i] = base[i] + 3 * (z[i + a*d] + z[i + b*d] + z[i + c*d]);
                            }
                            if (j === 0) bias = conv.sort()[Math.floor(q * (n - 1))];
                            let hits = 0;
                            for (let i = 0; i < n; i++) if (conv[i] > bias) hits++;
                            contrasts[Math.floor(j / 3)] += (j % 3 ? -0.5 : 1) * hits / n;
                        }
                        first += contrasts[0] * contrasts[1];
                        second += contrasts[0] * contrasts[2];
                    }
                }
            }
        }
        return {
            score: Math.sqrt(Math.max(0, Math.min(first, second)) / count),
            rows: starts.flatMap(i => [i, i + width - 1]),
            detail: 'MiniROCKET compared ' + count + ' convolution features with shuffled values in three ordered blocks of ' + width + ' observations.'
        };
    }

    // Z-normalized matrix profile, exact among the selected 24-value windows.
    // Exclude all overlaps. Keep up to 128 starts at each end of long series.
    function matrix(x) {
        const width = 24, starts = x.length - width + 1;
        const windows = [], offsets = [];
        for (let i = 0; i < starts; i++) {
            if (i >= 128 && i < starts - 128) continue;
            const z = unit(x.slice(i, i + width), true);
            if (!z) continue;
            windows.push(z);
            offsets.push(i);
        }
        const profile = new Float64Array(windows.length).fill(Infinity);
        const nearest = new Int32Array(windows.length).fill(-1);
        for (let i = 0; i < windows.length; i++) {
            for (let j = i + 1; j < windows.length; j++) {
                if (offsets[j] - offsets[i] < width) continue;
                const d2 = 2 * width * (1 - dot(windows[i], windows[j]));
                if (d2 < profile[i]) { profile[i] = d2; nearest[i] = j; }
                if (d2 < profile[j]) { profile[j] = d2; nearest[j] = i; }
            }
        }
        let best = -1;
        for (let i = 0; i < profile.length; i++) {
            if (nearest[i] >= 0 && (best < 0 || profile[i] < profile[best])) best = i;
        }
        if (best < 0) return null;
        const a = offsets[best], b = offsets[nearest[best]];
        const score = 1 - profile[best] / (2 * width);
        return {
            score,
            rows: [a, a + width - 1, b, b + width - 1],
            detail: 'The closest nonoverlapping 24-step windows had correlation ' +
                score.toFixed(3) + ' across ' + windows.length + ' eligible starts.'
        };
    }

    // Exceptional model mining for one categorical grouping. Select one
    // membership predicate and its direction without inspecting review rows.
    function exceptional(x, y, groups) {
        if (!groups || groups.length !== x.length) return null;
        const available = [];
        const labels = new Set();
        for (let i = 0; i < x.length; i++) {
            if (typeof groups[i] !== 'string' || !groups[i].trim()) continue;
            available.push(i);
            labels.add(groups[i]);
            if (labels.size > 64) return null;
        }
        if (labels.size < 2) return null;
        const order = shuffled(available, 8173);
        const split = Math.floor(order.length / 2);
        const fit = order.slice(0, split), check = order.slice(split);
        function compare(rows, label) {
            const inside = [], outside = [];
            for (const i of rows) (groups[i] === label ? inside : outside).push(i);
            function coefficient(ids) {
                if (ids.length < 12) return null;
                const a = unit(ids.map(i => x[i]), true);
                const b = unit(ids.map(i => y[i]), true);
                return a && b ? dot(a, b) : null;
            }
            const a = coefficient(inside), b = coefficient(outside);
            return a === null || b === null ? null : {inside, outside, a, b, delta: a - b};
        }
        let selected, gap = -1, sign;
        for (const label of new Set(fit.map(i => groups[i]))) {
            const r = compare(fit, label);
            if (r && Math.abs(r.delta) > gap) {
                selected = label;
                gap = Math.abs(r.delta);
                sign = Math.sign(r.delta);
            }
        }
        if (gap < 0) return null;
        const r = compare(check, selected);
        if (!r) return null;
        return {
            score: Math.max(0, Math.min(gap, sign * r.delta)),
            rows: r.inside.slice(0, 3).concat(r.outside.slice(0, 3)),
            detail: 'Held-out correlation was ' + r.a.toFixed(2) + ' within the selected group (' +
                r.inside.length + ' rows) and ' + r.b.toFixed(2) + ' outside (' +
                r.outside.length + ' rows). The first three examples identify the group.'
        };
    }

    // Two-layer GraphSAGE with identity inputs and mean aggregation. Only
    // context edges propagate messages. Keep the endpoint domains separate.
    function graph(x, y) {
        const left = new Map(), right = new Map(), edges = new Map();
        let size = 0;
        function node(part, label) {
            if (!part.has(label)) part.set(label, size++);
            return part.get(label);
        }
        const key = (u, v) => u * 256 + v;
        for (let i = 0; i < x.length; i++) {
            const u = node(left, x[i]), v = node(right, y[i]);
            if (size > 256) return null;
            if (!edges.has(key(u, v))) edges.set(key(u, v), {u, v, i});
            if (edges.size > 1024) return null;
        }
        if (edges.size < 80 || left.size < 4 || right.size < 4) return null;
        const ordered = shuffled(Array.from(edges.values()), 24001);
        // Pre-assign every possible pair (including nonedges) to just one split.
        // Fitting must not consult withheld links when sampling negatives.
        function split(id) {
            let h = Math.imul(id + 1, 0x9e3779b1) >>> 0;
            h = Math.imul(h ^ (h >>> 16), 0x85ebca6b) >>> 0;
            return (h ^ (h >>> 13)) >>> 0;
        }
        const folds = [[], [], []];
        for (const e of ordered) {
            const slot = split(key(e.u, e.v)) % 5;
            folds[slot < 3 ? 0 : slot - 2].push(e);
        }
        const [context, fit, test] = folds;
        const adj = Array.from({length: size}, () => []);
        for (const {u, v} of context) {
            adj[u].push(v);
            adj[v].push(u);
        }
        const direct = adj.map(ns => {
            const a = new Float64Array(size);
            for (const j of ns) a[j] = 1;
            return unit(a, false);
        });
        // First-layer identity features after neighbor mean and L2 normalization.
        // The second layer concatenates direct and second-hop features, then
        // applies [diag(w), diag(w)] and ReLU. Each w is trained on link pairs.
        const features = adj.map((ns, i) => {
            if (!ns.length) return null;
            const a = new Float64Array(size);
            for (const j of ns) {
                for (let k = 0; k < size; k++) a[k] += direct[j][k] / ns.length;
            }
            for (let k = 0; k < size; k++) a[k] += direct[i][k];
            return a;
        });
        // Pair each link with a swapped right endpoint. Never choose a known
        // edge as a negative or reuse training contrasts for evaluation.
        const used = new Set();
        function comparisons(part, fold) {
            const pairs = [];
            for (let i = 0; i < part.length; i++) {
                const e = part[i];
                const a = features[e.u], b = features[e.v];
                if (!a || !b) continue;
                for (let step = 1; step < part.length; step++) {
                    const other = part[(i + step) % part.length];
                    const target = key(e.u, other.v);
                    const c = features[other.v];
                    if (!c || split(target) % 5 !== fold || edges.has(target) || used.has(target)) continue;
                    used.add(target);
                    const delta = new Float64Array(size);
                    for (let k = 0; k < size; k++) delta[k] = a[k] * (b[k] - c[k]);
                    pairs.push({delta, row: e.i});
                    break;
                }
            }
            return pairs;
        }
        const train = comparisons(fit, 3), review = comparisons(test, 4);
        if (train.length < 10 || review.length < 10) return null;
        const weights = new Float64Array(size).fill(1);
        function margin(delta) {
            let z = 0;
            for (let k = 0; k < size; k++) z += weights[k] * weights[k] * delta[k];
            return z;
        }
        // Pairwise logistic loss on the difference of two embedding dot products.
        for (let epoch = 0; epoch < 8; epoch++) {
            for (const {delta} of train) {
                const step = 0.15 / (1 + Math.exp(margin(delta)));
                for (let k = 0; k < size; k++) {
                    weights[k] = Math.min(3, weights[k] * (1 + 2 * step * delta[k]));
                }
            }
        }
        let wins = 0;
        for (const item of review) {
            item.value = margin(item.delta);
            wins += item.value > 0 ? 1 : item.value === 0 ? 0.5 : 0;
        }
        review.sort((a, b) => b.value - a.value);
        return {
            score: wins / review.length,
            rows: review.slice(0, 5).map(p => p.row),
            detail: 'GraphSAGE ranked recorded links against swapped endpoints in ' +
                review.length + ' held-out comparisons across ' + edges.size + ' distinct links.'
        };
    }

    return function otherVision(method, x, y, groups) {
        if (!x || !y || x.length !== y.length || x.length < 160 || x.length > 4096 ||
            !x.every(Number.isFinite) || !y.every(Number.isFinite)) return null;
        switch (method) {
            case 'minirocket': return rocket(x);
            case 'matrix': return matrix(x);
            case 'graphsage': return graph(x, y);
            case 'emm': return exceptional(x, y, groups);
            default: return null;
        }
    };
})();
