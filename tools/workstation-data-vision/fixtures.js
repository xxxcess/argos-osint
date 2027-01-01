// Seeded synthetic data only. Families 6 and 7 never enter representation training.
function sourceRandom(seed) {
    return () => {
        seed = (Math.imul(1664525, seed) + 1013904223) >>> 0;
        return (seed + .5) / 4294967296;
    };
}

function noise(r) {
    return Math.sqrt(-2 * Math.log(r())) * Math.sin(2 * Math.PI * r());
}

function pairExample(r, kind, n) {
    const x = [], y = [];
    const sign = r() > .5 ? -1 : 1, width = .08 + r() * .32;
    const nullShape = Math.floor(4 * r());
    for (let i = 0; i < n; i++) {
        let a = noise(r), b = noise(r), t = (2 * r() - 1) * Math.PI;
        if (kind === 0) {
            if (nullShape === 1) { a = r(); b = r(); }
            if (nullShape === 2) { a = Math.exp(.65 * a); b = Math.exp(.65 * b); }
            if (nullShape === 3) { a += 2 * Math.round(r()); b += 3 * Math.round(r()); }
        }
        if (kind === 1) b = a + width * b;
        if (kind === 2) { a = t / 1.7; b = a * a + width * b; }
        if (kind === 3) { a = Math.cos(t) + width * a / 2; b = Math.sin(t) + width * b / 2; }
        if (kind === 4) {
            const center = r() < .5 ? -1 : 1;
            a = center + (.18 + width) * a;
            b = center + (.18 + width) * b;
        }
        if (kind === 5) b = a * (r() < .5 ? -1 : 1) + width * b;
        if (kind === 6) { a = t; b = Math.sin(2 * t) + width * b; }
        if (kind === 7) { a = t; b = Math.floor(a) + width * b; }
        x.push(a);
        y.push(sign * b);
    }
    return r() < .5 ? [x, y] : [y, x];
}

function makeCase(track, index, seed) {
    const r = sourceRandom((seed * 7919 + index * 104729) >>> 0);
    const n = 384, positive = index % 2 === 1;
    const col = f => Array.from({length:n}, (_, i) => f(i));
    let columns, groups, row = null, kind = 0;
    if (track === "spatial") {
        kind = positive ? 1 + (index >> 1) % 7 : 0;
        columns = pairExample(r, kind, n);
    } else if (track === "temporal") {
        const period = [12, 24, 31, 48][(index >> 1) % 4];
        const phase = r() * 6;
        const x = col(i => .22 * noise(r) + Math.sin(phase + i * 2 * Math.PI / period));
        if (!positive) {
            for (let i = n - 1; i > 0; i--) {
                const j = Math.floor(r() * (i + 1));
                [x[i], x[j]] = [x[j], x[i]];
            }
        }
        columns = [x, col(() => noise(r))];
    } else if (track === "graph") {
        const x = col(() => Math.floor(24 * r()));
        const y = x.map(u => positive && r() < .92 ?
            6 * Math.floor(u / 6) + Math.floor(6 * r()) : Math.floor(24 * r()));
        columns = [x, y];
    } else if (track === "subgroup") {
        groups = col(() => r() > .5 ? "a" : "b");
        const x = col(() => noise(r));
        const y = x.map((u, i) => u * (positive && groups[i] === "a" ? -1 : 1) + .65 * noise(r));
        columns = [x, y];
    } else if (track === "layout") {
        const a = col(() => 2 * r() - 1), b = col(() => 2 * r() - 1);
        columns = [a, b, a, b, a, b].map(v => v.map(t => t + .06 * noise(r)));
        if (positive) {
            row = n - 1 - Math.floor(r() * 76);
            const field = Math.floor(6 * r());
            columns[field][row] += (columns[field][row] < 0 ? 1 : -1) * (.45 + .9 * r());
        }
    } else throw Error("unknown panel");
    return {columns, groups, positive, kind, row};
}

// Stress has disjoint seeds, weaker signals and independently shuffled fields.
function challenge(track, index, seed) {
    const t = makeCase(track, index, seed + 907);
    const r = sourceRandom(29273 * seed + 5419 * index);
    const [x,y] = t.columns;
    if (track === "layout") {
        for (const col of t.columns) for (let i = 0; i < col.length; i++) col[i] += .09 * noise(r);
        for (let i = t.columns.length - 1; i > 0; i--) {
            const j = Math.floor(r() * (i + 1));
            [t.columns[i], t.columns[j]] = [t.columns[j], t.columns[i]];
        }
    } else if (track === "temporal") {
        const base = Array.from({length:24}, () => noise(r));
        for (let i = 0; i < x.length; i++) {
            // Non-periodic controls retain strong local autocorrelation.
            x[i] = t.positive ? base[i % base.length] + .38 * noise(r) :
                .81 * (x[i - 1] || 0) + .58 * noise(r);
        }
    } else if (track === "graph") {
        for (let i = 0; i < y.length; i++) if (r() < .3) y[i] = Math.floor(r() * 24);
    } else if (track === "subgroup") {
        for (let i = 0; i < y.length; i++) y[i] += 1.7 * noise(r);
    } else {
        // Independent axes with matching single-field shapes on the negatives.
        const [a,b] = pairExample(r, 1 + (index >> 1) % 7, x.length);
        for (let i = 0; i < x.length; i++) {
            x[i] = a[i] + .34 * noise(r);
            y[i] = b[i] + .34 * noise(r);
        }
        if (!t.positive) {
            for (let i = y.length - 1; i > 0; i--) {
                const j = Math.floor((i + 1) * r());
                [y[i], y[j]] = [y[j], y[i]];
            }
        }
    }
    return t;
}
