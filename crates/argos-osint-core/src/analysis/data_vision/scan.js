// A strong motif can recur even when global order features are weak.
// In that case require a third disjoint occurrence before surfacing it.
function temporalVision(values) {
    const b = otherVision("matrix", values, values);
    if (!b || b.score <= otherCut("matrix")) return null;
    const a = otherVision("minirocket", values, values);
    if (a && a.score > otherCut("minirocket")) {
        return {rows:b.rows, score:b.score, detail:a.detail + " " + b.detail};
    }
    const [first, , second] = b.rows;
    const anchor = VisionMap.standard(values.slice(first, first + 24));
    if (!anchor) return null;
    for (let k = 0; k + 24 <= values.length; k++) {
        if (Math.abs(k - first) < 24 || Math.abs(k - second) < 24) continue;
        const z = VisionMap.standard(values.slice(k, k + 24));
        if (z && VisionMap.distance(anchor, z) < 2 * 24 * (1 - .8)) {
            return {rows:b.rows.concat([k, k + 23]), score:b.score,
                detail:b.detail + " Another disjoint window also correlated above 0.80 with the first."};
        }
    }
    return null;
}

// Workstation supplies complete numeric columns in deterministic Sentinel
// partition order. Keep that order for review IDs, including temporal results.
function dataVision(input) {
    const {columns, groups, times, graph} = JSON.parse(input);
    if (!Array.isArray(columns) || columns.length < 2 || columns.length > 6) return "[]";
    const n = columns[0].length;
    if (n < 160 || n > 4096 || columns.some(c => c.length !== n ||
        !c.every(v => Number.isFinite(v) && Math.abs(v) <= 1e100) ||
        !c.some(v => v !== c[0]))) return "[]";
    const leads = [];
    function add(method, hit, detail, order) {
        if (!hit || !Number.isFinite(hit.score) || !hit.rows.length || leads.length >= 4) return;
        const rows = hit.rows.map(i => order ? order[i] : i);
        leads.push({method, detail, rows: [...new Set(rows)].slice(0, 8)});
    }

    const [x, y] = columns;
    if (graph) {
        // Endpoint numbers are identifiers. Do not treat them as measurements.
        const g = otherVision("graphsage", x, y);
        if (g && g.score > otherCut("graphsage")) {
            add("GraphSAGE", g, g.detail + " Recorded links ranked higher " +
                (100 * g.score).toFixed(0) + "% of the time.");
        }
        return JSON.stringify(leads);
    }

    const split = Math.floor(n / 2);
    const fit = columns.map(c => c.slice(0, split));
    let winner = null;
    for (let i = 0; i < fit.length; i++) {
        for (let j = i + 1; j < fit.length; j++) {
            const votes = spatialMethods.map(m => spatialVision(m, fit[i], fit[j]));
            const support = votes.filter(v => v && v.score > 0).length;
            if (support < 2) continue;
            const priority = votes.reduce((s, v) => s + (v ? v.score : -1), 0);
            if (!winner || priority > winner.priority) winner = {i, j, priority, support};
        }
    }
    if (winner) {
        const {i, j, support} = winner;
        const rows = verifySpatial(columns[i], columns[j], split);
        if (rows) {
            add("Spatial relationship", {rows, score:support},
                "Fields " + (i + 1) + " and " + (j + 1) + " received " + support +
                " of 4 pattern votes. In " + (n - split) +
                " separate rows the association exceeded all 99 shuffled comparisons. " +
                "Examples come from the most overrepresented cell. Dependent records can mimic this pattern.");
        }
    }

    if (groups && groups.length === n) {
        const h = otherVision("emm", x, y, groups);
        if (h && h.score > otherCut("emm")) add("Subgroup", h, "Fields 1 and 2. " + h.detail);
    }
    if (times && times.length === n && times.every(Number.isFinite)) {
        const order = times.map((_, i) => i).sort((a, b) => times[a] - times[b]);
        const step = times[order[1]] - times[order[0]];
        if (step > 0 && Number.isFinite(step) && order.every((v, i) => !i ||
            Math.abs(times[v] - times[order[i - 1]] - step) <= 1e-8 * step)) {
            const values = order.map(i => x[i]);
            const hit = temporalVision(values);
            if (hit) add("Temporal pattern", hit, "Field 1. " + hit.detail, order);
        }
    }
    if (columns.length >= 4) {
        const a = layoutVision("deepinsight", columns), b = layoutVision("igtd", columns);
        if (a && b && a.score > layoutCut("deepinsight") && b.score > layoutCut("igtd")) {
            const rows = a.rows.filter(i => b.rows.includes(i));
            if (rows.length) add("Feature neighborhood", {rows, score:1},
                "DeepInsight and IGTD both flagged " + rows.length +
                " of the displayed review candidates. DeepInsight analysis. " + a.detail);
        }
    }
    return JSON.stringify(leads);
}
