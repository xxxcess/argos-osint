// Train the four small encoders offline. No user data or external weights.
// Reproducibility: node tools/workstation-data-vision/train.cjs
function fitVision() {
    const {map, conv, dense, vector, distance, embed} = VisionMap;
    const r = sourceRandom(7129);
    const cases = Array.from({length: 600}, (_, i) => {
        const kind = i % 6;
        const [x, y] = pairExample(r, kind, 160 + Math.floor(320 * r()));
        const grids = map(x, y);
        return {kind, grids, shape: descriptors(x, y, grids)};
    });

    // Small ScagCNN adaptation. Predict binned sparsity, squared rank association,
    // concentration, and a minimum spanning tree gap, rather than a class label.
    function descriptors(x, y, grids) {
        const rank = a => {
            const out = vector(a.length);
            a.map((_, i) => i).sort((i, j) => a[i] - a[j]).forEach((idx, k) => { out[idx] = k; });
            return VisionMap.standard(out);
        };
        const rx = rank(x), ry = rank(y);
        const corr = rx.reduce((s, a, i) => s + a * ry[i], 0) / rx.length;
        const bins = [], weights = [];
        grids[1].pixels.forEach((v, i) => {
            if (v > 0) { bins.push([i % 14, Math.floor(i / 14)]); weights.push(Math.expm1(v) / 144); }
        });
        const cost = vector(bins.length).fill(Infinity);
        cost[0] = 0;
        let longest = 0;
        for (let k = 0; k < bins.length; k++) {
            let j = -1;
            for (let i = 0; i < bins.length; i++) {
                if (cost[i] >= 0 && (j < 0 || cost[i] < cost[j])) j = i;
            }
            longest = Math.max(longest, cost[j]);
            cost[j] = -1;
            for (let i = 0; i < bins.length; i++) cost[i] = Math.min(cost[i], distance(bins[i], bins[j]));
        }
        return [corr ** 2, 1 - bins.length / 72, Math.min(1, Math.max(...weights) * 4),
            Math.min(1, (Math.sqrt(longest) - 1) / 3)];
    }

    function affineGrad(x, w, dy, out) {
        const dx = vector(x.length);
        for (let j = 0; j < dy.length; j++) {
            const base = (x.length + 1) * j;
            for (let k = 0; k < x.length; k++) {
                dx[k] += dy[j] * w[base + k];
                out[base + k] += dy[j] * x[k];
            }
            out[base + x.length] += dy[j];
        }
        return dx;
    }
    function fit(method) {
        const init = (n, scale) => Array.from({length:n}, () => noise(r) * scale);
        const width = {density:1, scag:4, masked:8, scatter:6}[method];
        const net = {filters:init(30, .22), head:init(width * 97, .09)};
        // Predict uncorrupted coarse cells from partially masked count maps.
        if (method === "masked") net.decoder = init(32 * (width + 1), .12);
        const params = Object.values(net), g = params.map(w => vector(w.length));
        const mean = params.map(w => vector(w.length)), variance = params.map(w => vector(w.length));
        let step = 0;
        function forward(grids) {
            const x = conv(grids, net.filters);
            const code = dense(x, net.head).map(Math.tanh);
            return {x, grids, code};
        }
        function backward({x, grids, code}, grad) {
            const dy = code.map((z, j) => grad[j] * (1 - z * z));
            const dx = affineGrad(x, net.head, dy, g[1]);
            conv(grids, net.filters, dx, g[0]);
        }
        function update(sample) {
            if (method === "masked") {
                const grids = sample.grids.map(v => ({size:v.size,
                    pixels:v.pixels.map(t => r() < .22 ? 0 : t)}));
                const h = forward(grids), target = vector(32);
                sample.grids.forEach(({size, pixels}, m) => {
                    const side = size / 4;
                    for (let i = 0; i < size; i++) for (let j = 0; j < size; j++) {
                        const cell = m * 16 + Math.floor(i / side) * 4 + Math.floor(j / side);
                        target[cell] += pixels[(i + 1) * (size + 2) + j + 1] / (side * side);
                    }
                });
                const grad = dense(h.code, net.decoder).map((v, i) => v - target[i]);
                backward(h, affineGrad(h.code, net.decoder, grad, g[2]));
                return;
            }
            const h = forward(sample.grids);
            if (method === "scatter") {
                // Siamese contrastive loss using synthetic family agreement.
                const same = r() < .5;
                const kind = (sample.kind + (same ? 0 : 1 + Math.floor(5 * r()))) % 6;
                const other = forward(cases[kind + 6 * Math.floor(100 * r())].grids);
                const d = Math.sqrt(distance(h.code, other.code) + 1e-8);
                const factor = same ? 1 : Math.min(0, 1 - 1.3 / d);
                const grad = h.code.map((v, i) => factor * (v - other.code[i]));
                backward(h, grad);
                backward(other, grad.map(v => -v));
            } else {
                const target = method === "scag" ? sample.shape : [sample.kind ? .85 : -.85];
                backward(h, h.code.map((z, i) => z - target[i]));
            }
        }
        for (let epoch = 0; epoch < 9; epoch++) {
            for (let start = 0; start < cases.length; start += 20) {
                g.forEach(a => a.fill(0));
                for (const item of cases.slice(start, start + 20)) update(item);
                step++;
                const rate = .007 * Math.sqrt(1 - .999 ** step) / (1 - .9 ** step);
                params.forEach((p, k) => {
                    for (let i = 0; i < p.length; i++) {
                        const d = g[k][i] / 20;
                        const m = mean[k][i] = .9 * mean[k][i] + .1 * d;
                        const v = variance[k][i] = .999 * variance[k][i] + .001 * d * d;
                        p[i] -= rate * m / (Math.sqrt(v) + 1e-8);
                    }
                });
            }
        }
        delete net.decoder;
        const gallery = Array.from({length:6}, () => Array(width).fill(0));
        for (const sample of cases) {
            embed(net, sample.grids).forEach((z, i) => { gallery[sample.kind][i] += z / 100; });
        }
        net.gallery = gallery;
        return net;
    }
    return Object.fromEntries(["density", "scag", "masked", "scatter"].map(key => [key, fit(key)]));
}
