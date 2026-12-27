/* Fleetworks Glass Canvas: deterministic SVG renderer. render(sceneIndex, t) with t in [0,1) loops seamlessly. */
const C = { bg:'#060709', cyan:'#24DCE3', gold:'#E5B869', mint:'#6EF2B0', violet:'#A584FF', blue:'#4C9BFF', coral:'#FF6B62', text:'#DCE8EE', dim:'#6F8290', ti:'#8C98A3' };
const TAU = Math.PI * 2;
const f = n => Math.round(n * 100) / 100;
const clamp = (x, a = 0, b = 1) => Math.max(a, Math.min(b, x));
const smooth = (a, b, x) => { const k = clamp((x - a) / (b - a)); return k * k * (3 - 2 * k); };
const frac = x => x - Math.floor(x);
const rnd = i => frac(Math.sin(i * 127.1 + 311.7) * 43758.5453);
const MOD = {
  ds:  { name:'DeepSets', c:C.mint },
  gnn: { name:'GNN', c:C.violet },
  cnn: { name:'CNN', c:C.blue },
  tcn: { name:'TCN', c:C.cyan },
  gru: { name:'GRU', c:'#59E6C9' },
};
const SLOTS_L = ['ds','gnn','cnn'], SLOTS_R = ['tcn','gru','cnn'];

/* ---------- svg primitives ---------- */
const poly = (p, fill, extra = '') => `<polygon points="${p.map(q => f(q[0]) + ',' + f(q[1])).join(' ')}" fill="${fill}" ${extra}/>`;
const line = (p, stroke, w = 1, extra = '') => `<polyline points="${p.map(q => f(q[0]) + ',' + f(q[1])).join(' ')}" fill="none" stroke="${stroke}" stroke-width="${w}" stroke-linejoin="round" stroke-linecap="round" ${extra}/>`;
const circ = (x, y, r, fill, extra = '') => `<circle cx="${f(x)}" cy="${f(y)}" r="${f(r)}" fill="${fill}" ${extra}/>`;
const ell = (x, y, rx, ry, fill, extra = '') => `<ellipse cx="${f(x)}" cy="${f(y)}" rx="${f(rx)}" ry="${f(ry)}" fill="${fill}" ${extra}/>`;
const rect = (x, y, w, h, fill, extra = '') => `<rect x="${f(x)}" y="${f(y)}" width="${f(w)}" height="${f(h)}" fill="${fill}" ${extra}/>`;
const text = (x, y, s, size = 12, fill = C.text, extra = '') => `<text x="${f(x)}" y="${f(y)}" font-size="${size}" fill="${fill}" ${extra}>${s}</text>`;
const mono = 'font-family="JBM"';
const glow = (x, y, r, color, op = 1) => `<circle cx="${f(x)}" cy="${f(y)}" r="${f(r)}" fill="url(#g${color.slice(1)})" opacity="${f(op)}"/>`;

/* ---------- isometric space: u right, v toward viewer (foreshortened), z up ---------- */
const P = (o, u, v, z = 0) => [o[0] + u, o[1] + v * 0.5 - z];

function prism(o, pts, z0, z1, top, side, edge, extra = '') {
  let s = '';
  const cu = pts.reduce((a, p) => a + p[0], 0) / pts.length, cv = pts.reduce((a, p) => a + p[1], 0) / pts.length;
  for (let i = 0; i < pts.length; i++) {
    const a = pts[i], b = pts[(i + 1) % pts.length];
    let nu = b[1] - a[1], nv = a[0] - b[0];
    if (nu * ((a[0] + b[0]) / 2 - cu) + nv * ((a[1] + b[1]) / 2 - cv) < 0) { nu = -nu; nv = -nv; }
    if (nv <= 0) continue;
    const shade = nu < -1 ? 1 : nu > 1 ? 0.55 : 0.8;
    const q = [P(o, a[0], a[1], z1), P(o, b[0], b[1], z1), P(o, b[0], b[1], z0), P(o, a[0], a[1], z0)];
    s += poly(q, side) + poly(q, '#000', `opacity="${f(1 - shade)}"`) + line([q[3], q[2]], edge, 0.7, 'opacity=".45"');
  }
  const t = pts.map(p => P(o, p[0], p[1], z1));
  s += poly(t, top, `stroke="${edge}" stroke-width="1" ${extra}`);
  return s;
}
function cyl(o, u, v, r, z0, z1, top, side, edge = 'none') {
  const [x, y0] = P(o, u, v, z0), y1 = y0 - (z1 - z0), ry = r * 0.5;
  return `<path d="M${f(x - r)},${f(y1)}L${f(x - r)},${f(y0)}A${r},${ry} 0 0 0 ${f(x + r)},${f(y0)}L${f(x + r)},${f(y1)}Z" fill="${side}"/>` + ell(x, y1, r, ry, top, `stroke="${edge}" stroke-width="1"`);
}
const screwHead = (o, u, v, z, r = 4) => { const [x, y] = P(o, u, v, z); return ell(x, y, r, r * .55, 'url(#steel)', 'stroke="#111" stroke-width=".6"') + line([[x - r * .6, y - r * .2], [x + r * .6, y + r * .2]], '#1a1f25', 1.2); };
/* recessed circular pocket that holds a rotating assembly */
function pocket(o, u, v, r, accent) {
  const [x, y] = P(o, u, v, 0);
  return ell(x, y, r + 5, (r + 5) * .5, '#232b33', 'stroke="#56636e" stroke-width="1"') + ell(x, y, r, r * .5, '#07090c', `stroke="${accent}" stroke-opacity=".45" stroke-width="1"`) + ell(x, y + 3, r - 3, (r - 3) * .5, '#0c1015');
}
/* extruded gear in horizontal (h), front-facing (uz) or side-facing (vz) plane */
function gear(o, c, r, teeth, ang, thick, plane, fill, edge, hub = true) {
  const pts = [];
  for (let i = 0; i < teeth; i++) {
    const a = ang + i * TAU / teeth, s = TAU / teeth;
    for (const [k, rr] of [[0, .84], [.18, 1], [.45, 1], [.63, .84]]) pts.push([Math.cos(a + k * s) * r * rr, Math.sin(a + k * s) * r * rr]);
  }
  const map = (x, y, d) => plane === 'h' ? P(o, c[0] + x, c[1] + y, c[2] + d) : plane === 'uz' ? P(o, c[0] + x, c[1] + d, c[2] + y) : P(o, c[0] + d + x * .46, c[1] + x, c[2] + y);
  let s = '';
  for (let d = 0; d < thick; d += 1.5) s += poly(pts.map(p => map(p[0], p[1], d)), '#3a434d', 'stroke="#20262d" stroke-width=".5"');
  s += poly(pts.map(p => map(p[0], p[1], thick)), fill, `stroke="${edge}" stroke-width="1"`);
  if (hub) {
    const ring = (rr, fl, ex = '') => poly(Array.from({ length: 28 }, (_, i) => map(Math.cos(i / 28 * TAU) * rr, Math.sin(i / 28 * TAU) * rr, thick + .5)), fl, ex);
    s += ring(r * .55, 'none', 'stroke="#222a32" stroke-width="2"') + ring(r * .2, '#141a20', `stroke="${edge}"`);
    for (let i = 0; i < 4; i++) { const a = ang + i * TAU / 4; const p = map(Math.cos(a) * r * .38, Math.sin(a) * r * .38, thick + 1); s += circ(p[0], p[1], Math.max(1.2, r * .06), '#0b0f13'); }
  }
  return s;
}

/* ---------- wires and signals ---------- */
function along(pts, k) {
  const L = []; let tot = 0;
  for (let i = 1; i < pts.length; i++) { const d = Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]); L.push(d); tot += d; }
  let d = frac(k) * tot;
  for (let i = 0; i < L.length; i++) { if (d <= L[i]) { const r = L[i] ? d / L[i] : 0; return [pts[i][0] + (pts[i + 1][0] - pts[i][0]) * r, pts[i][1] + (pts[i + 1][1] - pts[i][1]) * r]; } d -= L[i]; }
  return pts[pts.length - 1];
}
function bez(a, b, horiz = true) {
  const m = horiz ? [(a[0] + b[0]) / 2, a[1], (a[0] + b[0]) / 2, b[1]] : [a[0], (a[1] + b[1]) / 2, b[0], (a[1] + b[1]) / 2];
  return Array.from({ length: 25 }, (_, i) => { const k = i / 24, j = 1 - k; return [j*j*j*a[0] + 3*j*j*k*m[0] + 3*j*k*k*m[2] + k*k*k*b[0], j*j*j*a[1] + 3*j*j*k*m[1] + 3*j*k*k*m[3] + k*k*k*b[1]]; });
}
function wire(pts, color, on, t, o = {}) {
  if (!on) return line(pts, '#27313a', 2, 'stroke-dasharray="3 6"');
  const n = o.n || 2, speed = o.speed || 3, phase = o.phase || 0, w = o.w || 1.6;
  let s = line(pts, color, w * 4, 'opacity=".10"') + line(pts, color, w, 'opacity=".55"');
  for (let i = 0; i < n; i++) {
    const k = t * speed + phase + i / n;
    for (let j = 5; j >= 0; j--) { const q = along(pts, k - j * .014); s += circ(q[0], q[1], (w + 1.4) * (1 - j * .13), color, `opacity="${f(1 - j * .17)}"`); }
    const h = along(pts, k); s += glow(h[0], h[1], 13, color, .9) + circ(h[0], h[1], 1.7, '#fff');
    for (let p = 0; p < 2; p++) { const id = i * 7 + p + Math.round(phase * 50), q = along(pts, k - .02 - rnd(id) * .05); s += circ(q[0] + (rnd(id + 3) - .5) * 12, q[1] + (rnd(id + 9) - .5) * 12, .9, color, 'opacity=".8"'); }
  }
  return s;
}

/* ---------- module dies: each type has its own geometry instead of a label ---------- */
function glyph(o, u, v, z, type, on, t) {
  const col = on ? MOD[type].c : '#3b4650';
  const q = (x, y) => P(o, u + x, v + y, z);
  const dot = (x, y, r, i) => { const p = q(x, y), a = on ? .55 + .45 * Math.sin(TAU * (t * 4 + i * .13)) : 1; return (on ? glow(p[0], p[1], r * 3, col, a * .7) : '') + ell(p[0], p[1], r, r * .7, col, `opacity="${f(.5 + .5 * a)}"`); };
  let s = '';
  if (type === 'ds') [[-20,-14],[6,-22],[22,-4],[-4,2],[-24,16],[12,20],[30,18],[-8,-6]].forEach((p, i) => s += dot(p[0], p[1], 3, i));
  if (type === 'gnn') { const n = [[-26,0],[-6,-22],[0,8],[22,-8],[14,24]]; [[0,1],[0,2],[1,2],[1,3],[2,3],[2,4],[3,4]].forEach(e => s += line([q(...n[e[0]]), q(...n[e[1]])], col, 1.2, 'opacity=".8"')); n.forEach((p, i) => s += dot(p[0], p[1], 3.5, i)); }
  if (type === 'cnn') for (let i = 0; i < 4; i++) for (let j = 0; j < 4; j++) { const x = -26 + i * 14, y = -26 + j * 14, k = Math.floor(t * 16) % 9; const hot = on && i >= k % 3 && i < k % 3 + 2 && j >= Math.floor(k / 3) % 3 && j < Math.floor(k / 3) % 3 + 2; s += poly([q(x, y), q(x + 10, y), q(x + 10, y + 10), q(x, y + 10)], col, `opacity="${hot ? 1 : .3}"`); }
  if (type === 'tcn') [8, 4, 2, 1].forEach((n, r) => { for (let i = 0; i < n; i++) { const x = -28 + (i + .5) * 56 / n, y = 24 - r * 16; s += dot(x, y, 2.4, i + r * 3); if (r < 3) s += line([q(x, y), q(-28 + (Math.floor(i / 2) + .5) * 56 / (n / 2), y - 16)], col, .9, 'opacity=".7"'); } });
  if (type === 'gru') { const ring = r => Array.from({ length: 33 }, (_, i) => q(Math.cos(i / 32 * TAU) * r, Math.sin(i / 32 * TAU) * r)); s += line(ring(28), col, 2) + line(ring(14), col, 1.2, 'stroke-dasharray="4 4"'); const a = TAU * t * 3; s += dot(Math.cos(a) * 28, Math.sin(a) * 28, 4.5, 0) + dot(Math.cos(a + Math.PI) * 28, Math.sin(a + Math.PI) * 28, 3, 4) + dot(0, 0, 4, 2); }
  return s;
}
function die(o, u, v, type, on, t) {
  const box = (hu, hv) => [[u - hu, v], [u, v - hv], [u + hu, v], [u, v + hv]];
  const col = on ? MOD[type].c : '#323c45';
  let s = '';
  if (on) { const p = P(o, u, v, 0); s += `<g transform="translate(${f(p[0])},${f(p[1])}) scale(1,.5)">${glow(0, 0, 90, MOD[type].c, .45)}</g>`; }
  for (let i = 0; i < 6; i++) { const k = (i + .5) / 6; for (const [a, b, dx] of [[[u - 66, v], [u, v + 56], -4], [[u + 66, v], [u, v + 56], 4]]) { const x = a[0] + (b[0] - a[0]) * k, y = a[1] + (b[1] - a[1]) * k; s += line([P(o, x, y, 3), P(o, x + dx, y + 6, 0)], on ? C.gold : '#4a535c', 1.6); } }
  s += prism(o, box(68, 58), 0, 7, '#171e26', '#2a333d', col);
  s += prism(o, box(52, 44), 7, 9, on ? '#0b1118' : '#0c0f13', '#1b222a', on ? col : '#222a32');
  return s + `<g>${glyph(o, u, v, 10, type, on, t)}</g>`;
}

/* ---------- boards ---------- */
function shape(kind, w, d) {
  if (kind === 'hex') return [[-w, 0], [-w + d, -d], [w - d, -d], [w, 0], [w - d, d], [-w + d, d]];
  if (kind === 'oct') return [[-w, -d * .28], [-w + d * .72, -d], [w - d * .72, -d], [w, -d * .28], [w, d * .28], [w - d * .72, d], [-w + d * .72, d], [-w, d * .28]];
  if (kind === 'notch') return [[-w, 0], [-w + d, -d], [-30, -d], [-16, -d + 16], [16, -d + 16], [30, -d], [w - d, -d], [w, 0], [w - d, d], [30, d], [16, d - 16], [-16, d - 16], [-30, d], [-w + d, d]];
  if (kind === 'slim') return [[-w, -d * .45], [-w + d * .55, -d], [w - d * .55, -d], [w, -d * .45], [w, d * .45], [w - d * .55, d], [-w + d * .55, d], [-w, d * .45]];
  return Array.from({ length: 36 }, (_, i) => { const a = i / 36 * TAU, c = Math.cos(a), s = Math.sin(a); return [Math.sign(c) * Math.abs(c) ** .8 * w, Math.sign(s) * Math.abs(s) ** .8 * d]; });
}
function board(o, pts, accent, seed, thick = 13, live = true) {
  const sh = P(o, 0, 0, -thick - 8);
  const w = Math.max(...pts.map(p => p[0])), d = Math.max(...pts.map(p => p[1]));
  let s = ell(sh[0], sh[1] + 6, w * .9, d * .42, '#000', 'opacity=".55" filter="url(#soft)"');
  s += prism(o, pts, -thick, -thick + 4, '#0a0d11', '#59646f', '#3a444e');
  s += prism(o, pts, -thick + 4, -4, '#0a0d11', '#10161c', accent);
  s += prism(o, pts, -4, 0, 'url(#pcb)', '#2b353f', live ? accent : '#35404a', 'stroke-opacity=".75"');
  for (let i = 0; i < 20; i++) {
    const a = (rnd(seed + i) - .5) * 1.5 * w, b = (rnd(seed + i + 40) - .5) * 1.2 * d, l = 18 + rnd(seed + i + 80) * 40, dir = a < 0 ? 1 : -1;
    if (Math.abs(a) / w + Math.abs(b) / d > .92) continue;
    s += line([P(o, a, b), P(o, a + l * dir, b), P(o, a + (l + 10) * dir, b + 10)], accent, .8, `opacity="${live ? .28 : .1}"`);
    const e = P(o, a, b); s += ell(e[0], e[1], 2, 1.1, C.gold, 'opacity=".6"');
  }
  for (let i = 0; i < 14; i++) { const a = (rnd(seed + i + 200) - .5) * 1.3 * w, b = (rnd(seed + i + 240) - .2) * .65 * d; if (Math.abs(a) / w + Math.abs(b) / d > .88) continue; s += prism(o, [[a - 6, b], [a, b - 5], [a + 6, b], [a, b + 5]], 0, 3, '#2a323b', '#1a2027', '#46525e'); }
  for (const [u, v] of [[-w + 26, 0], [w - 26, 0], [-w * .42, -d + 12], [w * .42, -d + 12], [-w * .42, d - 12], [w * .42, d - 12]]) { const p = P(o, u, v); s += ell(p[0], p[1], 8, 4.4, '#0b0e12', 'stroke="#7a8691"') + screwHead(o, u, v, 1); }
  for (let i = 0; i < 9; i++) { const k = (i - 4) * 9; s += line([P(o, k, d - 1, -5), P(o, k, d - 1, -thick + 3)], C.gold, 3, 'opacity=".75"'); }
  return s;
}
const standoff = (o, u, v, h) => cyl(o, u, v, 5, 0, h, '#aab4bd', 'url(#steelh)', '#e0e6ea');

window.FW = { C, TAU, f, clamp, smooth, frac, rnd, MOD, SLOTS_L, SLOTS_R, poly, line, circ, ell, rect, text, mono, glow, P, prism, cyl, screwHead, pocket, gear, along, bez, wire, die, glyph, board, shape, standoff };
