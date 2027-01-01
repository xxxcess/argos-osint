function transfer(csv) {
    // The frozen Palmer snapshot contains no quoted commas in these columns.
    // Group labels are used for follow-up only, never for scoring field pairs.
    const raw = csv.trim().split(/\r?\n/);
    const fields = raw.shift().split(",").slice(2, 6);
    const rows = raw.map(v => v.split(",")).filter(values =>
        values.slice(2, 6).every(v => v.trim() && Number.isFinite(Number(v))));
    const r = sourceRandom(2027);
    for (let i = rows.length - 1; i > 0; i--) {
        const j = Math.floor(r() * (i + 1));
        [rows[i], rows[j]] = [rows[j], rows[i]];
    }
    const n = Math.floor(rows.length / 2);
    const rankings = [];
    for (let a = 0; a < fields.length; a++) for (let b = a + 1; b < fields.length; b++) {
        const x = rows.map(v => Number(v[2 + a])), y = rows.map(v => Number(v[2 + b]));
        const votes = spatialMethods.map(m => spatialVision(m, x.slice(0, n), y.slice(0, n)).score);
        function test(species) {
            const ids = rows.map((_, i) => i).filter(i => i >= n && (!species || rows[i][0] === species));
            return {group:species || "All", n:ids.length,
                r:correlation(ids.map(i => x[i]), ids.map(i => y[i]))};
        }
        rankings.push({fields:[fields[a], fields[b]], votes, review:
            [null, "Adelie", "Chinstrap", "Gentoo"].map(test)});
    }
    const columns = fields.map((_, i) => rows.map(v => Number(v[i + 2])));
    return {n:rows.length, rankings, leads:JSON.parse(dataVision(JSON.stringify({columns})))};
}
