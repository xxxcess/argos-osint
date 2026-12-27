/* Surrounding intelligence canvas: cards, charts, legend, top bar, timeline. */
(() => {
const { C, TAU, f, clamp, smooth, frac, rnd, MOD, SLOTS_L, SLOTS_R, poly, line, circ, ell, rect, text, mono, glow, glyph } = window.FW;
const title = s => s.toUpperCase();
function frame(c, name, accent, extra = '') {
  const { x, y, w, h } = c;
  return `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="10" fill="url(#glass)" stroke="#2a3a44" stroke-width="1"/>` +
    line([[x + 12, y + .5], [x + w * .38, y + .5]], accent, 1.6) +
    line([[x + w - 14, y + h - .5], [x + w - .5, y + h - .5], [x + w - .5, y + h - 14]], accent, 1.4, 'opacity=".7"') +
    circ(x + 16, y + 18, 3.2, accent) + glow(x + 16, y + 18, 9, accent, .8) +
    text(x + 27, y + 22, title(name), 11.5, '#B7C9D2', 'letter-spacing="1.3" font-weight="600"') + extra;
}
const tag = (x, y, s, col) => text(x, y, s, 11, col, `text-anchor="end" ${mono}`);
const bar = (x, y, w, h, k, col) => rect(x, y, w, h, '#141c23', `rx="${h / 2}"`) + rect(x, y, Math.max(h, w * clamp(k)), h, col, `rx="${h / 2}"`);

const R = {
  ingress(c, S, t) {
    const { x, y, w, h } = c, k = .18 + .8 * smooth(0, .85, t);
    let s = frame(c, 'Data ingress', C.cyan, tag(x + w - 12, y + 22, Math.round(k * 100) + '%', C.cyan));
    const rows = S.sources, rh = Math.min(22, (h - 66) / rows.length);
    rows.forEach((r, i) => { const yy = y + 38 + i * rh; s += text(x + 14, yy + 7, r, 11, C.dim, mono) + bar(x + w * .46, yy + 1, w * .54 - 14, 6, k * (1.25 - i * .17), [C.cyan, C.blue, C.mint, C.violet][i % 4]); });
    const n = Math.floor((w - 28) / 6), base = y + h - 8;
    for (let i = 0; i < n; i++) { const v = 3 + rnd(i + Math.floor(t * 24)) * 13; s += rect(x + 14 + i * 6, base - v, 3, v, i / n < k ? C.cyan : '#1c2830', 'opacity=".75"'); }
    return s;
  },
  graph(c, S, t) {
    const { x, y, w, h } = c, G = S.graph;
    let s = frame(c, G.name, C.violet, tag(x + w - 12, y + 22, G.stat, C.violet));
    const cx = x + w / 2, cy = y + h / 2 + 12, sx = w / 2 - 24, sy = h / 2 - 28;
    const hubs = G.clusters === 3 ? [[-.6, -.2], [.55, -.45], [.25, .5]] : [[-.45, 0], [.5, .05]];
    const nodes = [];
    hubs.forEach((hb, j) => { for (let i = 0; i < 8; i++) { const a = i / 8 * TAU + j, r = i ? .28 + rnd(i + j * 9) * .24 : 0; nodes.push({ j, p: [cx + (hb[0] + Math.cos(a) * r * .8) * sx, cy + (hb[1] + Math.sin(a) * r * 1.25) * sy] }); } });
    const cols = [C.violet, C.cyan, C.mint];
    hubs.forEach((_, j) => { if (G.clusters === 3) s += ell(nodes[j * 8].p[0], nodes[j * 8].p[1], sx * .38, sy * .52, cols[j], 'opacity=".07"') + ell(nodes[j * 8].p[0], nodes[j * 8].p[1], sx * .38, sy * .52, 'none', `stroke="${cols[j]}" stroke-dasharray="3 4" opacity="${f(smooth(.3 + j * .12, .45 + j * .12, t))}"`); });
    nodes.forEach((n, i) => { const h0 = nodes[n.j * 8]; if (i % 8) s += line([h0.p, n.p], cols[n.j], .9, 'opacity=".45"'); if (i % 8 > 1 && i % 3 === 0) s += line([nodes[i - 1].p, n.p], cols[n.j], .7, 'opacity=".3"'); });
    const sus = [nodes[0].p, nodes[3].p, nodes[11].p, nodes[8].p, nodes[G.clusters === 3 ? 17 : 13].p, nodes[0].p];
    const col = G.alert ? C.coral : C.gold, grow = smooth(.25, .7, t);
    s += line(sus, col, 1.8, `stroke-dasharray="7 4" stroke-dashoffset="${f(-t * 176)}" opacity="${f(grow)}"`);
    nodes.forEach((n, i) => s += circ(n.p[0], n.p[1], i % 8 ? 3 : 5.5, '#0b1117', `stroke="${cols[n.j]}" stroke-width="1.6"`));
    [0, 3, 11, 8].forEach(i => s += circ(nodes[i].p[0], nodes[i].p[1], 4, col, `opacity="${f(grow)}"`) + glow(nodes[i].p[0], nodes[i].p[1], 16, col, grow * .8));
    return s;
  },
  temporal(c, S, t) {
    const { x, y, w, h } = c, T = S.temporal;
    let s = frame(c, T.name, C.blue, tag(x + w - 12, y + 22, T.stat, C.blue));
    const x0 = x + 14, ww = w - 28, y0 = y + 36, hh = h - 46;
    if (T.kind === 'heat') {
      const nx = 24, ny = 5;
      for (let i = 0; i < nx; i++) for (let j = 0; j < ny; j++) { let v = rnd(i * 13 + j) * .55; const hot = i >= 15 && i <= 17; if (hot) v = .75 + rnd(i + j) * .25; s += rect(x0 + i * ww / nx, y0 + j * hh / ny, ww / nx - 2, hh / ny - 2, hot ? C.coral : C.blue, `rx="1.5" opacity="${f((.1 + v * .85) * (i / nx < .25 + t ? 1 : .25))}"`); }
    } else if (T.kind === 'bars') {
      const n = 40;
      for (let i = 0; i < n; i++) { const hot = i % 9 === 6, v = (hot ? .95 : .18 + rnd(i) * .38) * (.9 + .1 * Math.sin(TAU * (t * 2 + i / 9))); s += rect(x0 + i * ww / n, y0 + hh * (1 - v), ww / n - 2, hh * v, hot ? C.coral : C.blue, `opacity="${i / n < .3 + t ? .9 : .25}"`); }
    } else {
      [C.blue, C.mint, C.violet].forEach((col, j) => { const p = []; for (let i = 0; i <= 60; i++) { let v = .24 + j * .25 + Math.sin(i * .42 + j * 2 - TAU * t * 2) * .07 + rnd(i + j * 70) * .05; if (j === 1 && i > 38 && i < 48) v = .49 + (i % 3 ? .24 : -.18); p.push([x0 + i / 60 * ww, y0 + hh * v]); } s += line(p, col, 1.4); });
      s += rect(x0 + ww * .63, y0, ww * .17, hh, C.coral, `opacity="${f(.08 + .06 * Math.sin(TAU * t * 4))}"`);
    }
    s += line([[x0 + ww * frac(t), y0 - 2], [x0 + ww * frac(t), y0 + hh]], '#fff', 1, 'opacity=".6"');
    return s;
  },
  anomaly(c, S, t) {
    const { x, y, w, h } = c, A = S.anomaly, k = smooth(.3, .55, t);
    let s = frame(c, 'Anomaly detection', C.coral, tag(x + w - 12, y + 22, A.stat, C.coral));
    const x0 = x + 14, ww = w - 28, y0 = y + 36, hh = h - 46;
    if (A.kind === 'hist') {
      const n = 30; for (let i = 0; i < n; i++) { const g = Math.exp(-((i - 9) ** 2) / 22), tail = i > 22 && i < 27 ? .28 + rnd(i) * .15 : 0; s += rect(x0 + i * ww / n, y0 + hh * (1 - Math.max(.03, g * .9, tail)), ww / n - 2, hh * Math.max(.03, g * .9, tail), tail ? C.coral : '#3a5363', tail ? `opacity="${f(.4 + .6 * k)}"` : ''); }
      s += line([[x0 + ww * .7, y0], [x0 + ww * .7, y0 + hh]], C.coral, 1, 'stroke-dasharray="4 4"');
    } else {
      for (let i = 1; i < 4; i++) s += line([[x0, y0 + hh * i / 4], [x0 + ww, y0 + hh * i / 4]], '#18242c', 1);
      for (let i = 0; i < 70; i++) { const a = rnd(i) * TAU, r = Math.sqrt(rnd(i + 99)); s += circ(x0 + ww * (.34 + Math.cos(a) * r * .28), y0 + hh * (.62 + Math.sin(a) * r * .3), 2, '#5b7f93'); }
      [[.82, .18], [.88, .27], [.77, .24], [.91, .13]].forEach((p, i) => { const px = x0 + ww * p[0], py = y0 + hh * p[1]; s += circ(px, py, 3.6, C.coral) + glow(px, py, 14, C.coral, k) + circ(px, py, 4 + 9 * frac(t * 4 + i * .25), 'none', `stroke="${C.coral}" opacity="${f(k * (1 - frac(t * 4 + i * .25)))}"`); });
      s += ell(x0 + ww * .34, y0 + hh * .62, ww * .31, hh * .36, 'none', 'stroke="#46697c" stroke-dasharray="3 4"');
    }
    return s;
  },
  stats(c, S, t) {
    const { x, y, w, h } = c;
    let s = frame(c, 'Model execution', C.mint, tag(x + w - 12, y + 22, 'local', C.mint));
    const g = [['conf', S.conf, C.gold], ['load', .62 + .05 * Math.sin(TAU * t * 2), C.cyan], ['mem', .41, C.violet]];
    const r = Math.min(30, w / 3 / 2 - 12, (h - 70) / 2), cy = y + 40 + r;
    g.forEach(([n, v, col], i) => { const cx = x + w * (i + .5) / 3, val = i === 0 ? v * smooth(0, .75, t) : v, L = TAU * r; s += circ(cx, cy, r, 'none', 'stroke="#15202a" stroke-width="5"') + circ(cx, cy, r, 'none', `stroke="${col}" stroke-width="5" stroke-linecap="round" stroke-dasharray="${f(L * val)} ${f(L)}" transform="rotate(-90 ${cx} ${cy})"`) + text(cx, cy + 4.5, Math.round(val * 100), 13, C.text, `text-anchor="middle" ${mono}`) + text(cx, cy + r + 15, n, 11, C.dim, 'text-anchor="middle"'); });
    const yb = y + h - 9, p = []; for (let i = 0; i <= 40; i++) p.push([x + 14 + i * (w - 28) / 40, yb - rnd(i + 31 + Math.floor(t * 24 + i) % 40) * 9]);
    return s + (h > 126 ? line(p, C.mint, 1.2) : '');
  },
  modules(c, S, t) {
    const { x, y, w, h } = c, n = S.active.filter(Boolean).length;
    let s = frame(c, 'Neural modules', C.cyan, tag(x + w - 12, y + 22, `${n} on · ${6 - n} skip`, C.cyan));
    const cw = (w - 28) / 3, ch = (h - 40) / 2;
    [...SLOTS_L, ...SLOTS_R].forEach((m, i) => {
      const col = i < 3 ? i : i - 3, row = i < 3 ? 0 : 1, xx = x + 14 + col * cw, yy = y + 32 + row * ch, on = S.active[i];
      s += rect(xx + 2, yy + 2, cw - 4, ch - 4, on ? '#0d1a21' : '#0a0d11', `rx="6" stroke="${on ? MOD[m].c : '#2a333b'}" stroke-width="1" ${on ? '' : 'stroke-dasharray="3 3"'}`);
      s += `<g transform="translate(${f(xx + cw / 2)},${f(yy + ch / 2 - 6)}) scale(${f(Math.min(.5, ch / 100))},${f(Math.min(.8, ch / 66))})">${glyph([0, 0], 0, 0, 0, m, on, t)}</g>`;
      s += text(xx + cw / 2, yy + ch - 7, MOD[m].name + (m === 'cnn' ? (i < 3 ? ' 1' : ' 2') : ''), 11, on ? C.text : C.dim, 'text-anchor="middle"');
    });
    return s;
  },
  pathway(c, S, t) {
    const { x, y, w, h } = c;
    let s = frame(c, 'Decision pathway', C.gold);
    const xs = [x + 24, x + w * .34, x + w * .63, x + w - 26], mid = y + h / 2 + 12, d = (h - 60) / 2;
    const nodes = [[[xs[0], mid]], [[xs[1], mid - d], [xs[1], mid], [xs[1], mid + d]], [[xs[2], mid - d / 2], [xs[2], mid + d / 2]], [[xs[3], mid]]];
    const win = [0, S.win, S.win > 1 ? 1 : 0, 0], k = smooth(.1, .8, t) * 3;
    for (let l = 0; l < 3; l++) nodes[l].forEach((a, i) => nodes[l + 1].forEach((b, j) => { const on = i === win[l] && j === win[l + 1] && k > l; s += line(window.FW.bez(a, b), on ? C.gold : '#23303a', on ? 2.4 : 1); if (on) { const p = window.FW.along(window.FW.bez(a, b), t * 6 + l * .2); s += glow(p[0], p[1], 10, C.gold, 1); } }));
    nodes.forEach((col, l) => col.forEach((p, i) => { const on = i === win[l] && k >= l; s += l === 3 ? poly([[p[0], p[1] - 11], [p[0] + 11, p[1]], [p[0], p[1] + 11], [p[0] - 11, p[1]]], on && k > 2.9 ? C.gold : '#0b1117', `stroke="${C.gold}" stroke-width="1.6"`) : circ(p[0], p[1], 6, on ? C.gold : '#0b1117', `stroke="${on ? C.gold : '#4b5c68'}" stroke-width="1.5"`); }));
    return s;
  },
  insights(c, S, t) {
    const { x, y, w, h } = c;
    let s = frame(c, 'Insights · evidence', C.gold);
    const rh = (h - 36) / 3;
    S.insights.forEach(([label, v, alert], i) => {
      const k = smooth(.3 + i * .13, .42 + i * .13, t), yy = y + 34 + i * rh, col = alert ? C.coral : C.mint;
      s += `<g opacity="${f(.18 + .82 * k)}">` + rect(x + 12, yy + 3, 3, rh - 9, col) + text(x + 23, yy + 14, label, 12) + bar(x + 23, yy + rh - 13, w - 80, 4, v * k, col) + tag(x + w - 12, yy + rh - 8, v.toFixed(2), col) + '</g>';
    });
    return s;
  },
  actions(c, S, t) {
    const { x, y, w, h } = c, k = smooth(.66, .8, t);
    let s = frame(c, 'Recommended action', C.gold, tag(x + w - 12, y + 22, k > .5 ? 'ready' : 'forming', k > .5 ? C.gold : C.dim));
    const bh = Math.min(40, h - 76), by = y + 34;
    if (k > 0) s += rect(x + 12, by, w - 24, bh, C.gold, `rx="7" opacity="${f(k * .14)}"`);
    s += rect(x + 12, by, w - 24, bh, 'none', `rx="7" stroke="${C.gold}" stroke-width="${f(1 + k * .8)}" opacity="${f(.4 + .6 * k)}"`) + text(x + 25, by + bh / 2 + 4.5, '▶  ' + S.actions[0], 13, '#F6DFB4', 'font-weight="600"');
    S.actions.slice(1).forEach((a, i) => { const bw = (w - 32) / 2, xx = x + 12 + i * (bw + 8); s += rect(xx, by + bh + 8, bw, 26, '#0d141a', 'rx="6" stroke="#31424e"') + text(xx + bw / 2, by + bh + 25, a, 11.5, '#A9BDC8', 'text-anchor="middle"'); });
    return s;
  },
  legend(c, S, t) {
    const { x, y, w, h } = c;
    let s = frame(c, 'Legend', C.dim);
    const items = [['Signal moving', 0], ['Active pathway', 1], ['Skipped pathway', 2], ['Anomaly', 3], ['Final decision', 4]];
    const two = w >= 300, rows = two ? 3 : 5, rh = (h - 34) / rows;
    items.forEach(([n, k], i) => {
      const xx = x + 14 + (two ? (i % 2) * (w - 20) / 2 : 0), yy = y + 34 + (two ? Math.floor(i / 2) : i) * rh + rh / 2;
      if (k === 0) { s += line([[xx, yy], [xx + 30, yy]], C.cyan, 1, 'opacity=".4"'); const px = xx + 30 * frac(t * 4); s += circ(px, yy, 3, C.cyan) + glow(px, yy, 9, C.cyan, 1); }
      if (k === 1) s += line([[xx, yy], [xx + 30, yy]], C.mint, 2.4);
      if (k === 2) s += line([[xx, yy], [xx + 30, yy]], '#475560', 2, 'stroke-dasharray="3 5"');
      if (k === 3) s += circ(xx + 15, yy, 4.5, C.coral) + glow(xx + 15, yy, 13, C.coral, .9);
      if (k === 4) s += poly([[xx + 15, yy - 7], [xx + 23, yy], [xx + 15, yy + 7], [xx + 7, yy]], C.gold) + glow(xx + 15, yy, 15, C.gold, .7);
      s += text(xx + 40, yy + 4, n, 11.5, '#AFC1CB');
    });
    return s;
  },
};

function topbar(S) {
  let s = rect(0, 0, 1920, 48, '#090C10', 'opacity=".92"') + line([[0, 48], [1920, 48]], '#1c2a33', 1);
  s += poly([[18, 24], [30, 12], [42, 24], [30, 36]], 'none', `stroke="${C.cyan}" stroke-width="1.8"`) + poly([[24, 24], [30, 18], [36, 24], [30, 30]], C.gold);
  s += text(52, 29, 'FLEETWORKS', 15, C.text, 'font-weight="700" letter-spacing="3.5"');
  ['Workstation', 'Vigil'].forEach((a, i) => { const x = 228 + i * 128, on = S.app === a; s += rect(x, 11, 118, 27, on ? '#0f2329' : 'none', `rx="6" stroke="${on ? C.cyan : '#24323b'}"`) + text(x + 59, 29, a, 12.5, on ? C.cyan : C.dim, 'text-anchor="middle" font-weight="600"'); });
  s += text(506, 29, S.task, 13, '#A9BDC8') + text(1508, 29, S.core, 12, C.gold, 'text-anchor="end" letter-spacing="2" font-weight="600"');
  s += rect(1530, 12, 226, 25, '#0b1a15', 'rx="12" stroke="#245441"') + circ(1546, 24.5, 4, C.mint) + glow(1546, 24.5, 11, C.mint, 1) + text(1558, 29, 'LOCAL · ON-DEVICE ONLY', 11, C.mint, mono);
  s += text(1900, 29, S.clock, 12, C.dim, `text-anchor="end" ${mono}`);
  return s;
}
function timeline(S, t) {
  let s = rect(12, 994, 1896, 74, 'url(#glass)', 'rx="10" stroke="#2a3a44"');
  [42, 82, 122].forEach((x, i) => { s += circ(x, 1031, i === 1 ? 19 : 15, '#0d161c', `stroke="${i === 1 ? C.cyan : '#31424e'}"`);
    if (i === 1) s += rect(x - 6, 1024, 4, 14, C.cyan) + rect(x + 2, 1024, 4, 14, C.cyan);
    else { const d = i ? 1 : -1; s += poly([[x - 5 * d, 1025], [x + 3 * d, 1031], [x - 5 * d, 1037]], '#A9BDC8') + rect(x + 4 * d - 1, 1025, 2, 12, '#A9BDC8'); } });
  s += text(150, 1035, '1×', 12, C.dim, mono);
  const x0 = 188, w = 1180, names = ['Ingest', 'Embed', ...'Modules,Correlate,Fuse,Decide'.split(',')], cuts = [0, .12, .26, .52, .68, .84, 1];
  names.forEach((n, i) => { const a = x0 + w * cuts[i], b = x0 + w * cuts[i + 1], on = t >= cuts[i] && t < cuts[i + 1]; s += rect(a + 2, 1026, b - a - 4, 8, '#14202a', 'rx="4"') + rect(a + 2, 1026, Math.max(0, Math.min(b - a - 4, x0 + w * t - a)), 8, i > 3 ? C.gold : C.cyan, 'rx="4" opacity=".8"') + text(a + 3, 1017, n, 11.5, on ? C.text : C.dim); });
  S.marks.forEach(m => s += poly([[x0 + w * m, 1039], [x0 + w * m + 5, 1048], [x0 + w * m - 5, 1048]], C.coral));
  for (let i = 0; i <= 80; i++) s += line([[x0 + w * i / 80, 1053], [x0 + w * i / 80, 1053 + (i % 10 ? 3 : 7)]], '#2c3c47', 1);
  const px = x0 + w * t; s += line([[px, 1020], [px, 1058]], '#fff', 1.5) + circ(px, 1030, 6, '#fff') + glow(px, 1030, 18, C.cyan, 1);
  s += rect(1404, 1008, 490, 46, '#090f14', 'rx="23" stroke="#31424e"') + circ(1428, 1031, 16, '#10242b', `stroke="${C.cyan}"`) + rect(1424.5, 1022, 7, 12, C.cyan, 'rx="3.5"') + `<path d="M1420,1031a8,8 0 0 0 16,0M1428,1039v4" fill="none" stroke="${C.cyan}" stroke-width="1.5"/>`;
  for (let i = 0; i < 16; i++) { const h = 3 + Math.abs(Math.sin(TAU * (t * 5 + i * .17))) * 14 * Math.sin(Math.PI * (i + 1) / 17); s += rect(1454 + i * 5, 1031 - h / 2, 2.5, h, C.cyan, 'opacity=".7"'); }
  s += text(1548, 1035.5, S.ask, 12.5, '#93A8B4') + circ(1872, 1031, 14, C.gold) + text(1872, 1036, '↑', 15, '#10130f', 'text-anchor="middle" font-weight="700"');
  return s;
}
window.HUD = { R, topbar, timeline };
})();
