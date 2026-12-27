/* Five concepts: machine geometry, spatial composition, scenario data and data-flow routing. */
(() => {
const F = window.FW, { C, TAU, f, clamp, smooth, frac, rnd, MOD, SLOTS_L, SLOTS_R, poly, line, circ, ell, rect, text, glow, P, prism, cyl, wire, bez, die, board, shape, standoff } = F;
const card = (k, x, y, w, h) => ({ k, x, y, w, h });
/* rails: left and right columns either side of a centred machine */
const column = (x, w, list, y = 60) => list.map(([k, h]) => { const c = card(k, x, y, w, h); y += h + 10; return c; });

const SCENES = [
{ slug:'01-geneva-indexer', mech:'geneva', core:'CORE 01 · GENEVA INDEXER', app:'Workstation', task:'Ledger Q3 · suspicious relationship discovery', clock:'14:22:07',
  shape:'hex', cx:960, gap:286, w:262, cards:[...column(14, 372, [['ingress',168],['graph',246],['temporal',150],['modules',176],['legend',142]]), ...column(1534, 372, [['anomaly',180],['stats',150],['pathway',170],['insights',210],['actions',170]])],
  active:[1,1,0,1,0,0], win:0, conf:.91, marks:[.34,.57,.71], ask:'“Why is vendor 0417 linked?”',
  sources:['ledger.parquet','vendors.csv','payments.db','owners.json'], graph:{name:'Entity relationships', stat:'ring of 4', alert:true, clusters:2}, temporal:{name:'Payment timing', kind:'bars', stat:'9-day cycle'}, anomaly:{kind:'hist', stat:'4 outliers'},
  insights:[['Circular transfers: 4 entities',.93,true],['Shared bank account, 2 vendors',.88,true],['Amounts sit under approval limit',.76,false]], actions:['Hold vendor 0417 payments','Trace funds','Export case'] },
{ slug:'02-magnetic-fusion-chamber', mech:'magnetic', core:'CORE 02 · MAGNETIC FUSION CHAMBER', app:'Vigil', task:'Outbound network watch · unfamiliar destination', clock:'02:13:44',
  shape:'oct', cx:640, gap:282, w:256, cards:[...column(1256, 320, [['ingress',176],['anomaly',200],['temporal',170],['graph',200],['legend',118]]), ...column(1586, 320, [['modules',176],['stats',142],['pathway',162],['insights',218],['actions',150]])],
  active:[0,1,0,1,1,0], win:2, conf:.87, marks:[.29,.41,.63], ask:'“Block it and show the parent process”',
  sources:['socket events','dns cache','process tree','tls metadata'], graph:{name:'Process to host', stat:'new host', alert:true, clusters:2}, temporal:{name:'Beacon interval', kind:'bars', stat:'every 60 s'}, anomaly:{kind:'scatter', stat:'rare ASN'},
  insights:[['Regular 60 s beacon, low jitter',.91,true],['Destination never seen before',.86,true],['Parent: unsigned updater',.72,true]], actions:['Quarantine connection','Allow once','Inspect binary'] },
{ slug:'03-mechanical-differential', mech:'differential', core:'CORE 03 · MECHANICAL DIFFERENTIAL', app:'Workstation', task:'Line 7 telemetry · repeated readings and equipment faults', clock:'09:41:30',
  shape:'notch', cx:1280, gap:286, w:262, cards:[...column(14, 320, [['ingress',176],['temporal',200],['anomaly',190],['stats',162],['legend',142]]), ...column(344, 320, [['graph',210],['modules',172],['pathway',150],['insights',200],['actions',150]])],
  active:[0,0,0,1,1,1], win:1, conf:.84, marks:[.31,.55], ask:'“Which sensor is stuck?”',
  sources:['vibration ×12','thermal ×8','pressure ×6','maint. log'], graph:{name:'Sensor coupling', stat:'S-14 isolated', alert:true, clusters:2}, temporal:{name:'Sensor traces', kind:'lines', stat:'flatline S-14'}, anomaly:{kind:'scatter', stat:'bearing drift'},
  insights:[['S-14 repeats one value, 212×',.97,true],['Bearing vibration rising',.82,true],['Thermal channel agrees',.69,false]], actions:['Schedule bearing inspection','Swap S-14','Mute channel'] },
{ slug:'04-helical-compute-engine', mech:'helical', core:'CORE 04 · HELICAL COMPUTE ENGINE', app:'Vigil', task:'Filesystem burst · correlating with application activity', clock:'23:07:12',
  shape:'slim', cx:960, gap:292, w:250, cards:[...column(14, 330, [['ingress',160],['temporal',170],['graph',212],['anomaly',188],['legend',128]]).map((c, i) => ({ ...c, x: c.x + (i % 2) * 30 })),
    ...column(1576, 330, [['modules',168],['stats',136],['pathway',152],['insights',218],['actions',146]]).map((c, i) => ({ ...c, x: c.x - (i % 2) * 30 }))],
  active:[1,1,0,1,1,0], win:0, conf:.95, marks:[.22,.3,.38,.47], ask:'“Pause that process now”',
  sources:['fs events','process log','app focus','file entropy'], graph:{name:'App to files', stat:'1 writer', alert:true, clusters:2}, temporal:{name:'File changes / s', kind:'heat', stat:'1,840 in 9 s'}, anomaly:{kind:'hist', stat:'entropy ↑'},
  insights:[['1,840 renames from one process',.96,true],['Write entropy near random',.92,true],['No user input during burst',.81,false]], actions:['Suspend process','Snapshot files','Review diff'] },
{ slug:'05-harmonic-resonator', mech:'resonator', core:'CORE 05 · HARMONIC RESONATOR', app:'Workstation', task:'Cross-dataset entity resolution · hidden clusters', clock:'16:58:03',
  shape:'round', cx:960, gap:286, w:262, cards:[card('graph',14,60,452,330), ...column(14, 350, [['ingress',160],['modules',170],['legend',142]], 400).map(c => c), card('temporal',14,900,350,86), ...column(1556, 350, [['anomaly',188],['stats',150],['pathway',168],['insights',224],['actions',150]])],
  active:[1,1,1,0,0,0], win:1, conf:.89, marks:[.44,.66], ask:'“Who connects these three groups?”',
  sources:['crm.csv','invoices.db','domains.json','filings.pdf'], graph:{name:'Hidden entity clusters', stat:'3 clusters', alert:false, clusters:3}, temporal:{name:'Activity', kind:'bars', stat:'synchronous'}, anomaly:{kind:'scatter', stat:'2 bridges'},
  insights:[['3 clusters share one agent',.89,false],['14 records resolve to 5 entities',.94,false],['Bridge entity hides ownership',.73,true]], actions:['Merge entity records','Open graph','Flag bridge'] },
];
/* scene 5 keeps its large cluster graph clear of the machine */
SCENES[4].cards[0] = card('graph',14,60,364,330);

const LY = [306, 471, 636], FY = 852, IY = 142;

function machine(S, t) {
  const M = window.MECH[S.mech], cx = S.cx, sx = [cx - S.gap, cx + S.gap], W = S.w, D = 122;
  const on = i => !!S.active[i], colOf = i => MOD[(i < 3 ? SLOTS_L : SLOTS_R)[i % 3]].c;
  const fw = S.gap + W + 6, fd = 162, iw = S.gap + W - 30;
  const fo = [cx, FY], io = [cx, IY];
  let s = '';
  /* floor grid and chassis light */
  for (let i = -8; i <= 8; i++) s += line([[cx + i * 70 - 300, 760], [cx + i * 70 + 300, 1060]], '#11202a', 1, 'opacity=".55"') + line([[cx + i * 70 + 300, 760], [cx + i * 70 - 300, 1060]], '#11202a', 1, 'opacity=".55"');
  s += `<g transform="translate(${cx},540) scale(1,1.1)">${glow(0, 0, 560, C.cyan, .09)}</g>`;

  /* rear frame rails tie the boards into one instrument */
  for (const x of [sx[0] - W + 46, sx[0] + W - 46, sx[1] - W + 46, sx[1] + W - 46]) s += line([[x, IY], [x, FY - 30]], '#1b232c', 9) + line([[x - 2, IY], [x - 2, FY - 30]], '#46525e', 1.5);

  /* fusion board */
  s += board(fo, shape(S.shape === 'round' ? 'round' : S.shape === 'slim' ? 'slim' : 'hex', fw, fd), C.gold, 900, 20);
  for (let i = 0; i < 2; i++) {
    const ids = i ? [3, 4, 5] : [0, 1, 2], live = ids.some(on);
    s += wire([[sx[i], LY[2] + 40], [sx[i], FY - 44], [cx + (i ? 150 : -150), FY - 8], [cx + (i ? 60 : -60), FY - 4]], i ? C.violet : C.cyan, live, t, { w: 2.2, n: 3, phase: .5 + i * .1 });
  }
  s += M.big(fo, t);

  /* layers, bottom to top */
  for (let l = 2; l >= 0; l--) for (let side = 0; side < 2; side++) {
    const i = side * 3 + l, o = [sx[side], LY[l]], mir = side ? -1 : 1, col = colOf(i), a = on(i);
    /* vertical interconnects down to the next board: tips carry the bypass bus, inner pair carries the module */
    if (l < 2) {
      for (const k of [-1, 1]) s += wire([[o[0] + k * (W - 22), LY[l] + 10], [o[0] + k * (W - 22), LY[l + 1] - 2]], k * mir < 0 ? (side ? C.violet : C.mint) : C.blue, [0,1,2].slice(l + 1).some(n => on(side * 3 + n)) || a, t, { speed: 3, phase: l * .23 + side * .4 + k * .1, n: 1 });
      for (const k of [-44, 44]) s += wire([[o[0] + k, LY[l] + 20], [o[0] + k, LY[l + 1] - 26]], col, a, t, { speed: 4, phase: l * .3 + k * .01, n: 1 });
    }
    for (const u of [-W * .55, W * .55]) s += standoff([o[0], o[1] + 12], u, -18, 0);
    s += board(o, shape(S.shape, W, D), a ? col : '#3a4650', 30 * i + 7, 13, a);
    /* traces between die and mechanism; dormant modules stay dark */
    for (let k = -1; k <= 1; k++) s += wire([P(o, -mir * 46, k * 9, 1), P(o, -mir * 14, k * 18, 1), P(o, mir * 34, k * 18, 1), P(o, mir * 60, k * 9, 1)], col, a, t, { w: 1, n: 1, speed: 5, phase: k * .2 + l * .15 });
    s += wire([P(o, -mir * (W - 24), 0, 2), P(o, -mir * (W - 70), 14, 2), P(o, -mir * 150, 6, 2)], col, a, t, { n: 1, speed: 6, phase: l * .2 });
    const zoom = (u, v, inner) => { const p = P(o, u, v); return `<g transform="translate(${p[0]},${p[1]}) scale(1.24) translate(${-p[0]},${-p[1]})">${inner}</g>`; };
    s += zoom(-mir * 108, 0, die(o, -mir * 108, 0, (side ? SLOTS_R : SLOTS_L)[l], a, t));
    s += zoom(mir * 82, 0, M.small(o, mir * 82, 0, a, col, a ? t : 0, i));
    /* edge status lamps */
    for (let k = 0; k < 5; k++) { const p = P(o, mir * (W - 92) + (k - 2) * 8, 62, 2); s += ell(p[0], p[1], 2.6, 1.6, a && (Math.floor(t * 20) + k) % 5 < 3 ? col : '#19222a'); }
    if (l === 0) for (const k of [-44, 44]) s += wire([[o[0] + k, IY + 34], [o[0] + k, LY[0] - 24]], col, a, t, { speed: 4, phase: k * .01 + side * .2, n: 1 });
  }
  if (S.mech === 'helical') for (let side = 0; side < 2; side++) s += M.vertical(sx[side] + (side ? -1 : 1) * 4, IY + 30, LY[0] - 30, .5 - .5 * Math.cos(TAU * t * 2 + side), side ? C.violet : C.cyan, true) +
    M.vertical(sx[side] + (side ? W + 6 : -W - 6), IY + 8, FY - 16, .5 - .5 * Math.cos(TAU * (t + side * .25)), side ? C.violet : C.cyan, true);

  /* shared ingestion board */
  for (const x of [-iw + 30, iw - 30]) s += wire([[cx + x, IY + 14], [cx + x, LY[0] - 4]], x < 0 ? C.mint : C.violet, true, t, { n: 1, phase: x * .001 });
  s += board(io, shape(S.shape === 'round' ? 'round' : 'hex', iw, 100), C.cyan, 500, 14);
  for (let k = -3; k <= 3; k++) {
    const u = k * 36; s += wire([P(io, u * 2.6, -44, 2), P(io, u * 1.4, -20, 2), P(io, u, 8, 2)], [C.cyan, C.blue, C.mint][(k + 3) % 3], true, t, { w: 1, n: 1, speed: 4, phase: k * .13 });
    s += prism(io, [[u - 13, 12], [u, -1], [u + 13, 12], [u, 25]], 0, 8, '#1a232c', '#2b353f', (Math.floor(t * 24) + k + 7) % 7 < 3 ? C.cyan : '#4a5763');
    const p = P(io, u, 12, 9); s += ell(p[0], p[1], 5, 2.6, C.cyan, `opacity="${f(.3 + .7 * Math.abs(Math.sin(TAU * (t * 3 + k * .11))))}"`);
  }
  for (const k of [-1, 1]) for (let j = 0; j < 4; j++) { const u = k * (iw - 120 + j * 17); s += cyl(io, u, -4 + j % 2 * 14, 6.5, 0, 14, '#c0c9d0', 'url(#steelh)', '#fff'); }
  s += wire([P(io, -iw + 40, 0, 3), P(io, -150, 26, 3), P(io, iw * .0, 44, 3), P(io, 150, 26, 3), P(io, iw - 40, 0, 3)], C.mint, true, t, { n: 4, speed: 1 });
  return { svg: s, sx, fw, iw };
}

/* branching connections from board terminals out to the nearest card edge */
function links(S, t, m) {
  const anchors = {
    ingress: [[S.cx - m.iw, IY], [S.cx + m.iw, IY], C.cyan], graph: [[m.sx[0] - S.w, LY[0]], [m.sx[1] + S.w, LY[0]], C.violet],
    temporal: [[m.sx[0] - S.w, LY[1]], [m.sx[1] + S.w, LY[1]], C.blue], anomaly: [[m.sx[0] - S.w, LY[2]], [m.sx[1] + S.w, LY[2]], C.coral],
    modules: [[m.sx[0] - S.w, LY[1]], [m.sx[1] + S.w, LY[1]], C.mint], stats: [[m.sx[0] - S.w, LY[0]], [m.sx[1] + S.w, LY[0]], C.mint],
    pathway: [[S.cx - m.fw, FY - 2], [S.cx + m.fw, FY - 2], C.gold], insights: [[S.cx - m.fw + 50, FY + 26], [S.cx + m.fw - 50, FY + 26], C.gold],
    actions: [[S.cx - m.fw + 100, FY + 52], [S.cx + m.fw - 100, FY + 52], C.gold],
  };
  let s = '';
  S.cards.forEach((c, i) => {
    const a = anchors[c.k]; if (!a) return;
    const left = c.x + c.w / 2 < S.cx, from = a[left ? 0 : 1];
    /* cards in an outer column connect through the gutter behind the inner column */
    const to = [left ? c.x + c.w : c.x, clamp(from[1], c.y + 26, c.y + c.h - 16)];
    const gated = (c.k === 'insights' && t < .28) || (c.k === 'actions' && t < .64);
    s += wire(bez(from, to), a[2], !gated, t, { n: 2, speed: 2, phase: i * .17, w: 1.3 });
    if (!gated) s += circ(from[0], from[1], 4.5, '#081015', `stroke="${a[2]}" stroke-width="1.6"`) + circ(to[0], to[1], 4, a[2]);
  });
  return s;
}

const DEFS = () => {
  const lg = (id, stops, x2 = 0, y2 = 1) => `<linearGradient id="${id}" x1="0" y1="0" x2="${x2}" y2="${y2}">${stops.map(([o, c, a = 1]) => `<stop offset="${o}" stop-color="${c}" stop-opacity="${a}"/>`).join('')}</linearGradient>`;
  const rg = c => `<radialGradient id="g${c.slice(1)}"><stop offset="0" stop-color="${c}" stop-opacity=".8"/><stop offset=".35" stop-color="${c}" stop-opacity=".28"/><stop offset="1" stop-color="${c}" stop-opacity="0"/></radialGradient>`;
  return '<defs>' + [...new Set([C.cyan, C.gold, C.mint, C.violet, C.blue, C.coral, '#59E6C9'])].map(rg).join('') +
    lg('pcb', [[0, '#1a242e', .97], [.5, '#0d131a', .97], [1, '#151e27', .97]], 1, 1) + lg('glass', [[0, '#141c24', .97], [1, '#090c11', .97]]) +
    lg('metal', [[0, '#c3ccd4'], [.35, '#69747f'], [.6, '#8f9aa4'], [1, '#3b444e']], 1, 1) + lg('brass', [[0, '#f6dca6'], [.4, '#a98545'], [.7, '#d9b473'], [1, '#6c5228']], 1, 1) +
    lg('steel', [[0, '#eef3f6'], [1, '#57626d']], 1, 1) + `<linearGradient id="steelh" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="14" y2="0" spreadMethod="reflect"><stop offset="0" stop-color="#57616b"/><stop offset="1" stop-color="#c5ced6"/></linearGradient>` +
    `<radialGradient id="sphere" cx=".35" cy=".3" r=".75"><stop offset="0" stop-color="#fff"/><stop offset=".18" stop-color="#c3d0da"/><stop offset=".55" stop-color="#55646f"/><stop offset=".9" stop-color="#141b22"/><stop offset="1" stop-color="#2b7d86"/></radialGradient>` +
    '<filter id="soft" x="-50%" y="-100%" width="200%" height="300%"><feGaussianBlur stdDeviation="12"/></filter></defs>';
};

window.SCENES = SCENES;
window.render = (idx, t) => {
  const S = SCENES[idx], m = machine(S, t);
  let s = DEFS() + rect(0, 0, 1920, 1080, C.bg);
  for (let x = 24; x < 1920; x += 32) for (let y = 72; y < 990; y += 32) s += circ(x, y, .8, '#1b2a34');
  s += links(S, t, m) + m.svg + S.cards.map(c => window.HUD.R[c.k](c, S, t)).join('') + window.HUD.topbar(S) + window.HUD.timeline(S, t);
  document.getElementById('stage').innerHTML = s;
};
})();
