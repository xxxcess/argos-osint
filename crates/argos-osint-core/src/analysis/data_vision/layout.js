// Fit a feature-to-pixel map on a complete numeric training partition.
// DeepInsight uses RBF kernel PCA. IGTD minimizes pairwise rank discrepancies.
// The shared detector is a locally fitted, masked cross filter on each image.
// It estimates each pixel from its nearest grid neighbors, never from itself.
const [layoutVision, layoutCut] = (() => {
    "use strict";

    function matrix(n, value) {
        return Array.from({ length: n }, (_, i) =>
            Array.from({ length: n }, (_, j) => value(i, j)));
    }

    // Symmetric Jacobi rotations for at most six columns. Fixed-order sweeps
    // and stable tie breaking make tied and nearly singular inputs repeatable.
    function axes(distance) {
        const n = distance.length;
        const kernel = matrix(n, (i, j) => Math.exp(-distance[i][j] / 2));
        const means = kernel.map(row => row.reduce((a, b) => a + b, 0) / n);
        const grand = means.reduce((a, b) => a + b, 0) / n;
        const a = matrix(n, (i, j) => kernel[i][j] - means[i] - means[j] + grand);
        const vectors = matrix(n, (i, j) => +(i === j));
        for (let sweep = 0; sweep < 20; sweep++) {
            let changed = false;
            for (let i = 0; i < n; i++) {
                for (let j = i + 1; j < n; j++) {
                    if (Math.abs(a[i][j]) <= 1e-12) continue;
                    changed = true;
                    const t = (a[j][j] - a[i][i]) / (2 * a[i][j]);
                    const tangent = (t < 0 ? -1 : 1) / (Math.abs(t) + Math.sqrt(1 + t * t));
                    const c = 1 / Math.sqrt(1 + tangent * tangent);
                    const s = c * tangent;
                    a[i][i] -= tangent * a[i][j];
                    a[j][j] += tangent * a[i][j];
                    a[i][j] = a[j][i] = 0;
                    for (let k = 0; k < n; k++) {
                        const u = vectors[k][i], v = vectors[k][j];
                        vectors[k][i] = c * u - s * v;
                        vectors[k][j] = s * u + c * v;
                        if (k === i || k === j) continue;
                        const left = a[k][i], right = a[k][j];
                        a[k][i] = a[i][k] = c * left - s * right;
                        a[k][j] = a[j][k] = s * left + c * right;
                    }
                }
            }
            if (!changed) break;
        }
        return a.map((_, k) => k).sort((i, j) => a[j][j] - a[i][i]).slice(0, 2)
            .map(k => vectors.map(v => v[k] * Math.sqrt(Math.max(0, a[k][k]))));
    }

    function deepInsight(distance, width) {
        const [x, y] = axes(distance);
        const scale = (v, size) => {
            const lo = Math.min(...v), range = Math.max(...v) - lo;
            return v.map(z => range > 1e-6 ? (z - lo) * size / range : size / 2);
        };
        const u = scale(x, width - 1), v = scale(y, 1);
        // Exact minimum-displacement rasterization. At most 6! assignments.
        // A five-field grid leaves the lower right cell empty.
        const cost = matrix(distance.length, (i, p) =>
            (u[i] - p % width) ** 2 + (v[i] - Math.floor(p / width)) ** 2);
        const pixels = [];
        let best = Infinity, answer = [];
        function visit(i, used, loss) {
            if (loss >= best) return;
            if (i === distance.length) {
                answer = pixels.slice();
                best = loss;
                return;
            }
            for (let p = 0; p < distance.length; p++) {
                if (used & (1 << p)) continue;
                pixels[i] = p;
                visit(i + 1, used | (1 << p), loss + cost[i][p]);
            }
        }
        visit(0, 0, 0);
        return answer;
    }

    // Average rank within ties on the strict upper triangle.
    function ranks(distance) {
        const n = distance.length;
        const result = matrix(n, () => 0);
        const pairs = [];
        for (let i = 0; i < n; i++) {
            for (let j = i + 1; j < n; j++) pairs.push([distance[i][j], i, j]);
        }
        pairs.sort((a, b) => a[0] - b[0]);
        for (let start = 0; start < pairs.length;) {
            let end = start + 1;
            while (end < pairs.length && pairs[end][0] - pairs[start][0] < 1e-12) end++;
            for (let k = start; k < end; k++) {
                const [, i, j] = pairs[k];
                result[i][j] = result[j][i] = (start + end - 1) / 2;
            }
            start = end;
        }
        return result;
    }

    function igtd(distance, grid) {
        const featureRank = ranks(distance), pixelRank = ranks(grid);
        function loss(order) {
            let sum = 0;
            for (let i = 0; i < order.length; i++) {
                for (let j = i + 1; j < order.length; j++) {
                    sum += Math.abs(featureRank[i][j] - pixelRank[order[i]][order[j]]);
                }
            }
            return sum;
        }
        let order = distance.map((_, i) => i);
        for (let step = 0; step < 32; step++) {
            let best = loss(order), chosen = order;
            for (let i = 0; i < order.length; i++) {
                for (let j = i + 1; j < order.length; j++) {
                    const candidate = order.slice();
                    candidate[i] = order[j];
                    candidate[j] = order[i];
                    const err = loss(candidate);
                    if (err < best) {
                        chosen = candidate;
                        best = err;
                    }
                }
            }
            if (chosen === order) break;
            order = chosen;
        }
        return order;
    }

    // A ridge term of 0.01 in standardized units makes each Gram matrix
    // positive definite, including for perfectly duplicated features.
    function filter(cov, center, neighbors) {
        const a = neighbors.map(i =>
            neighbors.map(j => cov[i][j] + (i === j ? 0.01 : 0)).concat(cov[i][center]));
        for (let i = 0; i < a.length; i++) {
            const pivot = a[i][i];
            for (let j = i; j <= a.length; j++) a[i][j] /= pivot;
            for (let k = 0; k < a.length; k++) {
                if (k === i) continue;
                const factor = a[k][i];
                for (let j = i; j <= a.length; j++) a[k][j] -= factor * a[i][j];
            }
        }
        const weights = a.map(row => row[a.length]);
        let variance = cov[center][center];
        for (let i = 0; i < neighbors.length; i++) {
            variance -= 2 * weights[i] * cov[center][neighbors[i]];
            for (let j = 0; j < neighbors.length; j++) {
                variance += weights[i] * weights[j] * cov[neighbors[i]][neighbors[j]];
            }
        }
        return { neighbors, weights, scale: Math.sqrt(Math.max(variance, 0.0025)) };
    }

    function scan(method, columns) {
        if (!["deepinsight", "igtd", "rawGrid", "allFields"].includes(method)) return null;
        if (!Array.isArray(columns) || columns.length < 4 || columns.length > 6) return null;
        const numericArray = values => Array.isArray(values) || values instanceof Float64Array;
        if (!numericArray(columns[0])) return null;
        const n = columns[0].length, d = columns.length;
        if (n < 160 || n > 4096) return null;
        const fit = Math.floor(n * 3 / 5);
        const review = fit + Math.floor((n - fit) / 2);
        const means = [], scales = [];
        for (const column of columns) {
            if (!numericArray(column) || column.length !== n) return null;
            let sum = 0, variance = 0, varies = false;
            for (let i = 0; i < n; i++) {
                if (!Number.isFinite(column[i])) return null;
                if (i < fit) {
                    sum += column[i];
                    if (column[i] !== column[0]) varies = true;
                }
            }
            const mean = sum / fit;
            for (let i = 0; i < fit; i++) variance += (column[i] - mean) ** 2;
            if (!varies || !(variance > 0) || !Number.isFinite(variance)) return null;
            means.push(mean);
            scales.push(Math.sqrt(variance / fit));
        }
        const z = (i, r) => (columns[i][r] - means[i]) / scales[i];
        const cov = matrix(d, () => 0);
        for (let i = 0; i < d; i++) {
            for (let j = 0; j <= i; j++) {
                let sum = 0;
                for (let r = 0; r < fit; r++) sum += z(i, r) * z(j, r);
                if (!Number.isFinite(sum)) return null;
                cov[i][j] = cov[j][i] = sum / fit;
            }
        }
        const distance = matrix(d, (i, j) => Math.max(0, cov[i][i] + cov[j][j] - 2 * cov[i][j]));
        const width = Math.ceil(d / 2);
        const grid = matrix(d, (i, j) =>
            (i % width - j % width) ** 2 + (Math.floor(i / width) - Math.floor(j / width)) ** 2);
        // Offline ablations hold the scoring rule fixed and change only adjacency.
        const pixels = method === "igtd" ? igtd(distance, grid) :
            method === "deepinsight" ? deepInsight(distance, width) : columns.map((_, i) => i);
        const filters = pixels.map((p, i) =>
            filter(cov, i, pixels.map((_, j) => j).filter(j =>
                method === "allFields" ? i !== j : grid[p][pixels[j]] === 1)));
        const calibration = [], ranked = [];
        for (let r = fit; r < n; r++) {
            let peak = -1, field = 0;
            for (let i = 0; i < d; i++) {
                const { neighbors, weights, scale } = filters[i];
                let residual = z(i, r);
                for (let j = 0; j < neighbors.length; j++) residual -= weights[j] * z(neighbors[j], r);
                const magnitude = Math.abs(residual) / scale;
                if (!Number.isFinite(magnitude)) return null;
                if (magnitude > peak) {
                    peak = magnitude;
                    field = i;
                }
            }
            if (r < review) calibration.push(peak);
            else ranked.push({ r, peak, field });
        }
        // Conservative review heuristic, not a calibrated probability.
        calibration.sort((a, b) => a - b);
        const last = calibration.length - 1;
        const low = calibration[Math.floor(last / 4)], high = calibration[Math.floor(last * 3 / 4)];
        const cutoff = Math.max(5, 1.25 * calibration[last], high + 3 * (high - low));
        if (!Number.isFinite(cutoff)) return null;
        ranked.sort((a, b) => b.peak - a.peak || a.r - b.r);
        const top = ranked[0];
        const hits = ranked.filter(item => item.peak > cutoff);
        const related = filters[top.field].neighbors.map(i => i + 1).join(", ");
        return {
            score: top.peak / cutoff,
            rows: hits.slice(0, 8).map(item => item.r),
            ranking: ranked.slice(0, 8).map(item => item.r),
            detail: hits.length + " of " + ranked.length + " review rows exceeded the local error cutoff. " +
                "The largest deviation was in field " + (top.field + 1) + " relative to fields " + related + "."
        };
    }

    return [scan, method => (method === "deepinsight" || method === "igtd") ? 1 : Infinity];
})();
