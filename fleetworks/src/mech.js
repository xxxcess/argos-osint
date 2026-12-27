/* The five electromechanical cores. small(): one per processing layer. big(): decision-fusion board. */
(() => {
const { C, TAU, f, clamp, smooth, frac, rnd, poly, line, circ, ell, text, glow, P, prism, cyl, screwHead, pocket, gear, wire } = window.FW;
const ring = (o, u, v, z, r, n = 40, a0 = 0, a1 = TAU) => Array.from({ length: n + 1 }, (_, i) => { const a = a0 + (a1 - a0) * i / n; return P(o, u + Math.cos(a) * r, v + Math.sin(a) * r, z); });

/* ---- 1. Geneva drive: true external Geneva kinematics, one index per driver revolution ---- */
function geneva(o, u, v, R, n, turns, on, col, z = 0) {
  const Cd = R / Math.cos(Math.PI / n), a = Cd * Math.sin(Math.PI / n), alpha = -Math.PI + TAU * frac(turns), lim = Math.PI / 2 - Math.PI / n;
  const beta = Math.abs(alpha) < lim ? Math.atan2(a * Math.sin(alpha), Cd - a * Math.cos(alpha)) : (alpha < 0 ? -1 : 1) * Math.PI / n;
  const th = -(Math.floor(turns) * TAU / n + beta + Math.PI / n);
  const engaged = on && Math.abs(alpha) < lim;
  let s = pocket(o, u, v, R + 4, col) + pocket(o, u - Cd, v, a + 7, col);
  const pts = [], sw = Math.max(3.2, R * .06), depth = Cd - a - sw;
  for (let i = 0; i < n; i++) {
    const sa = Math.PI + th + i * TAU / n, at = (r, off) => [Math.cos(sa) * r - Math.sin(sa) * off, Math.sin(sa) * r + Math.cos(sa) * off];
    pts.push(at(R, -sw - 1), at(depth, -sw), at(depth - sw * .8, 0), at(depth, sw), at(R, sw + 1));
    for (let k = 1; k < 9; k++) { const q = sa + .1 + (TAU / n - .2) * k / 9, r = R * (1 - .2 * Math.sin(Math.PI * k / 9)); pts.push([Math.cos(q) * r, Math.sin(q) * r]); }
  }
  const at = (p, h) => P(o, u + p[0], v + p[1], z + h), thick = Math.max(5, R * .1);
  for (let d = 2; d < thick; d += 1.5) s += poly(pts.map(p => at(p, d)), '#454f59');
  s += poly(pts.map(p => at(p, thick)), 'url(#metal)', `stroke="${on ? col : '#59646f'}" stroke-width="1.1"`);
  s += line(ring(o, u, v, z + thick + 1, R * .42), '#1c232b', 3) + cyl(o, u, v, R * .17, z + thick, z + thick + 7, 'url(#steel)', '#4b555f', on ? C.gold : '#777');
  for (let i = 0; i < n; i++) { const q = th + i * TAU / n + Math.PI + Math.PI / n, p = P(o, u + Math.cos(q) * R * .6, v + Math.sin(q) * R * .6, z + thick + 1); s += ell(p[0], p[1], R * .055, R * .033, '#0a0d11', 'stroke="#2b343d"'); }
  const du = u - Cd, pin = [du + Math.cos(alpha) * a, v + Math.sin(alpha) * a];
  s += cyl(o, du, v, a * .68, z, z + thick * .7, '#2d363f', '#1a2026', '#66727e');
  s += line(ring(o, du, v, z + thick * .7, a * .68, 30, alpha + 1, alpha + TAU - 1), C.gold, 2.2, 'opacity=".9"');
  s += prism(o, [[du - Math.sin(alpha) * 6, v + Math.cos(alpha) * 6], [pin[0] - Math.sin(alpha) * 5, pin[1] + Math.cos(alpha) * 5], [pin[0] + Math.sin(alpha) * 5, pin[1] - Math.cos(alpha) * 5], [du + Math.sin(alpha) * 6, v - Math.cos(alpha) * 6]], z + thick * .7, z + thick * .7 + 4, 'url(#metal)', '#3c454e', '#8b96a0');
  s += cyl(o, pin[0], pin[1], Math.max(3.5, R * .055), z + 2, z + thick + 9, C.gold, '#8a6c38', '#ffe3ae') + cyl(o, du, v, a * .2, z + thick * .7, z + thick + 6, 'url(#steel)', '#4b555f', '#aaa');
  if (engaged) { const p = P(o, pin[0], pin[1], z + thick + 9); s += glow(p[0], p[1], R * .4, C.gold, .9); }
  return s;
}

/* ---- 2. Electromagnetic chamber: ring of wound coils around a levitated conductive sphere ---- */
function coil(o, u, v, r, h, energy, col) {
  let s = cyl(o, u, v, r + 3, 0, 4, '#48525c', '#2a323b', '#77838e');
  s += cyl(o, u, v, r * .55, 4, h + 8, '#9aa5ae', '#57616b', '#ccd');
  for (let z = 5; z < h; z += 3.4) { const [x, y] = P(o, u, v, z); s += `<path d="M${f(x - r)},${f(y)}A${r},${r * .5} 0 0 0 ${f(x + r)},${f(y)}" fill="none" stroke="#B9733C" stroke-width="2.7"/>`; if (energy > .05) s += `<path d="M${f(x - r)},${f(y)}A${r},${r * .5} 0 0 0 ${f(x + r)},${f(y)}" fill="none" stroke="${col}" stroke-width="1.6" opacity="${f(energy * .85)}"/>`; }
  s += cyl(o, u, v, r + 1, h, h + 4, '#252d36', '#161c23', energy > .4 ? col : '#66727e') + screwHead(o, u, v, h + 9, r * .42);
  if (energy > .3) { const p = P(o, u, v, h / 2); s += glow(p[0], p[1], r * 2.6, col, energy * .55); }
  return s;
}
function chamber(o, u, v, R, n, t, on, col, big) {
  const aim = big ? aimAngle(t) : TAU * frac(t * 2);
  const coils = Array.from({ length: n }, (_, i) => { const a = i / n * TAU + Math.PI / n; const d = Math.atan2(Math.sin(a - aim), Math.cos(a - aim)); return { a, u: u + Math.cos(a) * R, v: v + Math.sin(a) * R, e: on ? clamp(1 - Math.abs(d) / 1.6) : 0 }; }).sort((p, q) => p.v - q.v);
  const sr = big ? 40 : 13, hz = (big ? 62 : 27) + (on ? Math.sin(TAU * t * 3) * (big ? 4 : 2) : 0), ch = big ? 40 : 16;
  let s = pocket(o, u, v, R + (big ? 30 : 13), col) + line(ring(o, u, v, 1, R), C.gold, big ? 3 : 1.5, 'opacity=".5"') + line(ring(o, u, v, 1, R * .56), col, 1, 'opacity=".6"');
  const c = P(o, u, v, hz);
  const draw = k => coil(o, k.u, k.v, big ? 21 : 8, ch, k.e, col) + (k.e > .25 ? line(Array.from({ length: 20 }, (_, i) => { const a = P(o, k.u, k.v, ch + 6), q = i / 19; return [a[0] + (c[0] - a[0]) * q, a[1] + (c[1] - a[1]) * q - Math.sin(Math.PI * q) * (big ? 34 : 10)]; }), col, big ? 1.8 : 1, `stroke-dasharray="6 5" stroke-dashoffset="${f(-t * 220)}" opacity="${f(k.e)}"`) : '');
  coils.filter(k => k.v <= v).forEach(k => s += draw(k));
  s += cyl(o, u, v, sr * .7, 0, big ? 9 : 4, '#1a222b', '#10151b', col) + ell(P(o, u, v, 8)[0], P(o, u, v, 8)[1], sr * .8, sr * .3, '#000', 'opacity=".5"');
  if (on) s += glow(c[0], c[1], sr * 2.4, col, .5);
  s += circ(c[0], c[1], sr, 'url(#sphere)', `stroke="${on ? col : '#56616b'}" stroke-width="1"`);
  for (const k of [-.45, 0, .45]) s += `<ellipse cx="${f(c[0])}" cy="${f(c[1] + k * sr)}" rx="${f(sr * Math.sqrt(1 - k * k))}" ry="${f(sr * .26 * Math.sqrt(1 - k * k))}" fill="none" stroke="#cfd8df" stroke-opacity=".28" transform="rotate(${f(Math.cos(aim) * 14)} ${f(c[0])} ${f(c[1])})"/>`;
  if (on) { const tip = [c[0] + Math.cos(aim) * sr, c[1] + Math.sin(aim) * sr * .5], end = [c[0] + Math.cos(aim) * sr * 1.5, c[1] + Math.sin(aim) * sr * .75]; s += line([tip, end], C.gold, big ? 4 : 2) + circ(end[0], end[1], big ? 4 : 2, '#fff') + glow(end[0], end[1], big ? 18 : 8, C.gold, 1); }
  coils.filter(k => k.v > v).forEach(k => s += draw(k));
  return s;
}
/* sphere hunts between competing outputs, then settles on the winning port */
function aimAngle(t) {
  const k = [[0, .5], [.16, 2.6], [.34, -.7], [.52, 1.9], [.66, .45], [.86, .45], [1, .5]];
  for (let i = 1; i < k.length; i++) if (t <= k[i][0]) return k[i - 1][1] + (k[i][1] - k[i - 1][1]) * smooth(k[i - 1][0], k[i][0], t);
  return .5;
}

/* ---- 3. Bevel differential: carrier speed is the mean of the two side gears ---- */
function differential(o, u, v, R, t, on, col, z0 = 0) {
  // whole-loop rates so the animation is seamless; 14T side gears drive 7T pinions
  const left = TAU * t * 1.5, right = TAU * t * .5, carrier = (left + right) / 2, spin = (left - right) / 2 * 14 / 7;
  const H = R * .72, W = R * .92;
  let s = pocket(o, u, v, R * 1.75, col);
  const bearing = du => prism(o, [[u + du - 7, v - R * .5], [u + du + 7, v - R * .5], [u + du + 7, v + R * .5], [u + du - 7, v + R * .5]], z0, z0 + H * .72, '#323b45', '#242c34', '#78848f') + screwHead(o, u + du, v - R * .38, z0 + H * .72, 3.5) + screwHead(o, u + du, v + R * .38, z0 + H * .72, 3.5);
  const shaft = (a, b) => line([P(o, u + a, v, z0 + H), P(o, u + b, v, z0 + H)], 'url(#steelh)', R * .16) + line([P(o, u + a, v, z0 + H + 2), P(o, u + b, v, z0 + H + 2)], '#e6edf2', 1.2, 'opacity=".7"');
  s += bearing(-W * 1.62) + shaft(-W * 1.72, -W * .55);
  s += gear(o, [u - W * 1.18, v, z0 + H], R * .5, 14, left, 7, 'vz', 'url(#brass)', '#f3d39a');
  s += gear(o, [u - W * .62, v, z0 + H], R * .64, 14, left, 8, 'vz', 'url(#metal)', on ? C.cyan : '#66727e');
  s += gear(o, [u, v - R * .5, z0 + H], R * .36, 7, spin, 6, 'uz', 'url(#brass)', '#f3d39a');
  const cage = (a, front) => { const pts = Array.from({ length: 25 }, (_, i) => { const q = a + (i / 24) * .5 - .25; return P(o, u, v + Math.cos(q) * R * .82, z0 + H + Math.sin(q) * R * .82); }); return line(pts, front ? '#9aa6b1' : '#39424b', 7); };
  for (let i = 0; i < 4; i++) { const a = carrier + i * TAU / 4; if (Math.cos(a) < 0) s += cage(a, false); }
  s += shaft(-W * .5, W * .5) + gear(o, [u, v, z0 + H + R * .48], R * .34, 7, -spin, 6, 'h', 'url(#brass)', '#f3d39a');
  s += gear(o, [u + W * .55, v, z0 + H], R * .64, 14, right, 8, 'vz', 'url(#metal)', on ? C.violet : '#66727e');
  s += shaft(W * .65, W * 1.72);
  s += gear(o, [u, v + R * .5, z0 + H], R * .36, 7, -spin, 6, 'uz', 'url(#brass)', '#f3d39a');
  for (let i = 0; i < 4; i++) { const a = carrier + i * TAU / 4; if (Math.cos(a) >= 0) s += cage(a, true); }
  s += gear(o, [u + W * 1.14, v, z0 + H], R * .5, 14, right, 7, 'vz', 'url(#brass)', '#f3d39a') + bearing(W * 1.62);
  if (on) { const p = P(o, u, v, z0 + H); s += glow(p[0], p[1], R * 1.3, C.gold, .25 + .15 * Math.sin(TAU * t * 4)); }
  return s;
}

/* ---- 4. Lead screw with a travelling conductive carriage ---- */
function screwH(o, u, v, len, pos, on, col, big, z0 = 0) {
  const r = big ? 11 : 6, z = z0 + (big ? 24 : 13), x0 = u - len / 2, x1 = u + len / 2;
  let s = '';
  const block = x => prism(o, [[x - 9, v - r * 2], [x + 9, v - r * 2], [x + 9, v + r * 2], [x - 9, v + r * 2]], z0, z + r + 3, '#343e48', '#252d36', '#7d8994') + screwHead(o, x, v, z + r + 3, big ? 4.5 : 3);
  s += prism(o, [[x0 - 14, v - r * 2.8], [x1 + 14, v - r * 2.8], [x1 + 14, v + r * 2.8], [x0 - 14, v + r * 2.8]], z0 - 3, z0 + 1, '#080b0f', '#1a2027', '#465360');
  s += line([P(o, x0, v - r * 2, z0 + 3), P(o, x1, v - r * 2, z0 + 3)], C.gold, 2, 'opacity=".6"');
  s += block(x0);
  const a = P(o, x0 + 8, v, z), b = P(o, x1 - 8, v, z);
  s += line([a, b], '#59646f', r * 2) + line([[a[0], a[1] - r * .45], [b[0], b[1] - r * .45]], '#c9d2da', r * .35);
  const off = frac(pos * len / 9);
  for (let x = a[0] + off * 9; x < b[0]; x += 9) s += line([[x, a[1] + r], [x + 4, a[1] - r]], '#1c232b', 2.2);
  const cx = x0 + 30 + (len - 60) * pos, hw = big ? 26 : 13;
  s += prism(o, [[cx - hw, v - r * 2.3], [cx + hw, v - r * 2.3], [cx + hw, v + r * 2.3], [cx - hw, v + r * 2.3]], z - r - 3, z + r + 4, 'url(#metal)', '#353f49', on ? col : '#66727e');
  s += prism(o, [[cx - hw * .6, v - r], [cx + hw * .6, v - r], [cx + hw * .6, v + r], [cx - hw * .6, v + r]], z + r + 4, z + r + 7, on ? col : '#2a323b', '#1a2027', on ? '#fff' : '#555');
  for (const k of [-.5, 0, .5]) s += line([P(o, cx + k * hw, v + r * 2.3, z - r), P(o, cx + k * hw, v + r * 2.3 + 6, z0 + 2)], C.gold, 2);
  if (on) { const p = P(o, cx, v, z + r + 8); s += glow(p[0], p[1], big ? 46 : 24, col, .85); }
  return s + block(x1);
}
function screwV(x, y0, y1, pos, col, on) {
  let s = line([[x, y0], [x, y1]], '#4f5a65', 9) + line([[x - 2, y0], [x - 2, y1]], '#c9d2da', 1.6);
  for (let y = y0 + frac(pos * 24) * 8; y < y1 - 3; y += 8) s += line([[x - 5, y + 3], [x + 5, y - 1]], '#171d24', 2);
  const y = y0 + 16 + (y1 - y0 - 32) * pos;
  s += `<rect x="${x - 16}" y="${f(y - 9)}" width="32" height="18" rx="3" fill="url(#metal)" stroke="${col}"/>` + line([[x - 10, y], [x + 10, y]], col, 3) + screwHead([x, y - 9], 0, 0, 0, 4);
  if (on) s += glow(x, y, 30, col, .8);
  for (const yy of [y0, y1]) s += `<rect x="${x - 12}" y="${yy - 5}" width="24" height="10" rx="2" fill="#2b343e" stroke="#7d8994"/>`;
  return s;
}

/* ---- 5. Harmonic resonator: reeds converge to a common phase as confidence builds ---- */
const syncLevel = t => smooth(.08, .68, t) * (1 - smooth(.9, 1, t));
function reed(o, u, v, h, i, t, on, col) {
  const sync = syncLevel(t), ph = rnd(i + 5) * TAU * (1 - sync), sw = on ? Math.sin(TAU * t * 12 + ph) * 5 : 0;
  const a = P(o, u, v, 0), b = P(o, u + sw, v, h), m = [a[0] + sw * .25, (a[1] + b[1]) / 2];
  const c = on ? (sync > .7 ? C.gold : col) : '#56616b';
  let s = ell(a[0], a[1], 4, 2.2, '#1a2027', 'stroke="#7d8994" stroke-width=".8"');
  if (on) for (const k of [-5, 5]) { const g = P(o, u + k, v, h); s += line([a, g], c, 1, 'opacity=".16"'); }
  s += `<path d="M${f(a[0])},${f(a[1])}Q${f(m[0])},${f(m[1])} ${f(b[0])},${f(b[1])}" fill="none" stroke="#aeb9c2" stroke-width="2.4"/>` + line([[b[0], b[1]], [b[0], b[1] + 6]], c, 4.4);
  if (on) s += glow(b[0], b[1], 9, c, .7);
  return s;
}
function combs(o, u, v, t, on, col) {
  let s = prism(o, [[u - 60, v - 13], [u + 60, v - 13], [u + 60, v + 13], [u - 60, v + 13]], 0, 4, '#10161d', '#232c35', on ? col : '#3a444e');
  for (let i = 0; i < 11; i++) s += reed([o[0], o[1] - 4], u - 50 + i * 10, v, 18 + 14 * Math.sin(Math.PI * (i + .5) / 11), i, t, on, col);
  return s + screwHead(o, u - 55, v, 5, 3) + screwHead(o, u + 55, v, 5, 3);
}
function resonator(o, u, v, R, t, col) {
  const sync = syncLevel(t);
  let s = pocket(o, u, v, R, col);
  [.9, .66, .42].forEach((k, j) => { s += line(ring(o, u, v, 2 + j * 3, R * k, 60), '#8a5a30', 7) + line(ring(o, u, v, 4 + j * 3, R * k, 60), j % 2 ? C.gold : col, 1.8, `stroke-dasharray="${5 + j * 3} 6" stroke-dashoffset="${f((j % 2 ? 1 : -1) * t * (11 + j * 3) * 8)}" opacity="${f(.45 + .55 * sync)}"`); });
  const reeds = Array.from({ length: 30 }, (_, i) => { const a = i / 30 * TAU; return { i, u: u + Math.cos(a) * R * .78, v: v + Math.sin(a) * R * .78 }; }).sort((a, b) => a.v - b.v);
  const hub = () => { let h = cyl(o, u, v, R * .2, 8, 24, 'url(#metal)', '#2f3842', C.gold) + cyl(o, u, v, R * .12, 24, 32 + 6 * sync, 'url(#brass)', '#7d6234', '#ffe3ae'); const p = P(o, u, v, 36); return h + glow(p[0], p[1], 30 + 60 * sync, C.gold, .25 + .6 * sync); };
  reeds.filter(r => r.v <= v).forEach(r => s += reed(o, r.u, r.v, 46, r.i, t, true, col));
  s += hub();
  for (let k = 0; k < 2; k++) { const p = frac(t * 4 + k / 2), c = P(o, u, v, 34); s += ell(c[0], c[1], R * (.2 + .9 * p), R * (.1 + .45 * p), 'none', `stroke="${C.gold}" stroke-width="1.4" opacity="${f(sync * (1 - p))}"`); }
  reeds.filter(r => r.v > v).forEach(r => s += reed(o, r.u, r.v, 46, r.i, t, true, col));
  return s;
}

const pingpong = x => .5 - .5 * Math.cos(TAU * x);
window.MECH = {
  geneva: {
    small: (o, u, v, on, col, t, i) => geneva(o, u + 16, v, 36, 6, on ? t * 3 + i * .17 : .02, on, col),
    big(o, t) {
      let s = geneva(o, 34, -4, 96, 8, t * 4 + .0, true, C.gold, 0);
      const lit = 3 + Math.floor(t * 4 + .5);
      for (let i = 0; i < 8; i++) { const a = -Math.PI / 2 + i * TAU / 8 + Math.PI / 8, pu = 34 + Math.cos(a) * 122, pv = -4 + Math.sin(a) * 118, on = i < lit; const p = P(o, pu, pv, 7); s += cyl(o, pu, pv, 9, 0, 6, on ? C.gold : '#1c242c', '#333d47', on ? '#ffe3ae' : '#66727e') + (on ? glow(p[0], p[1], 24, C.gold, .8) : ''); }
      for (const k of [-1, 1]) { const pu = 190 * k; s += prism(o, [[pu - 34, -26], [pu + 34, -26], [pu + 34, 26], [pu - 34, 26]], 0, 14, '#252e38', '#1b232b', '#7d8994') + screwHead(o, pu - 24, -16, 15) + screwHead(o, pu + 24, -16, 15) + screwHead(o, pu - 24, 16, 15) + screwHead(o, pu + 24, 16, 15); for (let j = 0; j < 4; j++) { const p = P(o, pu - 18 + j * 12, 0, 15); s += ell(p[0], p[1], 4, 2.5, j <= (t * 8) % 4 ? (k < 0 ? C.cyan : C.violet) : '#0a0e12'); } }
      return s;
    },
  },
  magnetic: {
    small: (o, u, v, on, col, t) => chamber(o, u + 6, v, 40, 6, t, on, col, false),
    big(o, t) {
      let s = chamber(o, 0, -2, 112, 8, t, true, C.cyan, true);
      [[-214, C.coral], [-168, C.violet], [168, C.mint], [214, C.gold]].forEach(([pu, c], i) => { const win = i === 3 && t > .64 && t < .9; s += prism(o, [[pu - 17, 0], [pu, -15], [pu + 17, 0], [pu, 15]], 0, win ? 20 : 11, win ? C.gold : '#232c36', '#1b232b', c); const p = P(o, pu, 0, win ? 21 : 12); s += glow(p[0], p[1], win ? 36 : 14, c, win ? 1 : .6); });
      return s;
    },
  },
  differential: {
    small: (o, u, v, on, col, t) => differential(o, u + 8, v, 29, on ? t : .13, on, col),
    big: (o, t) => differential(o, 0, 0, 92, t, true, C.gold),
  },
  helical: {
    small: (o, u, v, on, col, t, i) => screwH(o, u + 8, v, 122, on ? pingpong(t * 2 + i * .21) : .08, on, col, false),
    big(o, t) {
      const k = pingpong(t * 2);
      let s = screwH(o, 0, -46, 390, .08 + .42 * k, true, C.cyan, true) + screwH(o, 0, 42, 390, .92 - .42 * k, true, C.violet, true);
      const p = P(o, 0, -2, 12); s += prism(o, [[-28, -2], [0, -24], [28, -2], [0, 20]], 0, 10 + 8 * smooth(.6, 1, k), 'url(#brass)', '#7d6234', '#ffe3ae') + glow(p[0], p[1], 30 + 40 * k, C.gold, .3 + .7 * smooth(.6, 1, k));
      return s;
    },
    vertical: screwV,
  },
  resonator: {
    small: (o, u, v, on, col, t) => combs(o, u + 6, v, t, on, col),
    big: (o, t) => resonator(o, 0, -2, 138, t, C.cyan),
    syncLevel,
  },
};
})();
