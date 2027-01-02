// Shared, dependency-free kernels. All inputs come from the authorized numeric
// window. The two grids count observations, independent of render coordinates.
"use strict";
const VisionMap = (() => {
    const vector = n => new Float64Array(n);
    function standard(x) {
        const mean = x.reduce((a, b) => a + b, 0) / x.length;
        const s = Math.sqrt(x.reduce((a, b) => a + (b - mean) ** 2, 0) / x.length);
        if (!Number.isFinite(s) || !(s > 0)) return null;
        return Float64Array.from(x, t => (t - mean) / s);
    }

    function map(x, y) {
        const a = standard(x), b = standard(y);
        if (!a || !b) return null;
        return [8, 12].map(size => {
            const stride = size + 2;
            const pixels = vector(stride ** 2);
            const bin = v => 1 + Math.max(0, Math.min(size - 1, Math.floor(size * (.5 + v / 6))));
            for (let i = 0; i < a.length; i++) {
                pixels[bin(a[i]) * stride + bin(b[i])] += (size ** 2) / a.length;
            }
            for (let i = 0; i < pixels.length; i++) pixels[i] = Math.log1p(pixels[i]);
            return {size, pixels};
        });
    }

    // Shared 3x3 kernels, ReLU and 4x4 adaptive average pooling on each grid.
    // Optional derivatives are used only by the synthetic training tool.
    function conv(grids, weights, delta, gradient) {
        const blocks = weights.length / 10;
        const result = vector(blocks * 32);
        for (let m = 0; m < 2; m++) {
            const {size, pixels} = grids[m], stride = size + 2, side = size / 4;
            const offsets = [0, 1, 2, stride, stride + 1, stride + 2,
                2 * stride, 2 * stride + 1, 2 * stride + 2];
            for (let f = 0; f < blocks; f++) {
                const w = 10 * f, base = (2 * f + m) * 16;
                for (let r = 0; r < size; r++) {
                    for (let c = 0; c < size; c++) {
                        const p = r * stride + c;
                        let z = weights[w + 9];
                        for (let k = 0; k < 9; k++) z += weights[w + k] * pixels[p + offsets[k]];
                        if (z <= 0) continue;
                        const o = base + Math.floor(r / side) * 4 + Math.floor(c / side);
                        result[o] += z / (side * side);
                        if (delta) {
                            const g = delta[o] / (side * side);
                            for (let k = 0; k < 9; k++) gradient[w + k] += g * pixels[p + offsets[k]];
                            gradient[w + 9] += g;
                        }
                    }
                }
            }
        }
        return result;
    }

    function dense(x, w) {
        const width = x.length + 1, y = vector(w.length / width);
        for (let j = 0; j < y.length; j++) {
            let v = w[j * width + x.length];
            for (let k = 0; k < x.length; k++) v += w[j * width + k] * x[k];
            y[j] = v;
        }
        return y;
    }

    function embed(net, grids) {
        return dense(conv(grids, net.filters), net.head).map(Math.tanh);
    }

    function distance(x, y) {
        let sum = 0;
        for (let i = 0; i < x.length; i++) sum += (x[i] - y[i]) ** 2;
        return sum;
    }

    function lookup(code, gallery) {
        const distances = gallery.map(g => distance(code, g));
        const hit = Math.min(...distances.slice(1));
        return {score: (distances[0] - hit) / (distances[0] + hit + 1e-12),
            shape: distances.indexOf(hit, 1)};
    }
    return {standard, vector, map, conv, dense, embed, lookup, distance};
})();
