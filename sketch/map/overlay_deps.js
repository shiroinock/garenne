// 重ねるもの:依存(字面から数えたもの)。地面の配管、地区をまたぐ高架、選んだ建物の弧
"use strict";
const DECK = 20; // いちばん低い高架の高さ

// 地区をまたぐ依存を、地区の組ごとに束ねる。端は、つながる建物の重心にいちばん近い建物
function viaducts(city, way, town) {
  const sum = new Map(), boxes = city.plans[way].boxes;
  for (const [a, b] of town.links) {
    const da = city.buildings[a][1], db = city.buildings[b][1];
    if (da === db || city.buildings[a][2] > 2 || city.buildings[b][2] > 2) continue;
    const k = da + ">" + db;
    if (!sum.has(k)) sum.set(k, { from: da, to: db, n: 0, A: new Map(), B: new Map() });
    const v = sum.get(k);
    v.n++;
    v.A.set(a, (v.A.get(a) || 0) + 1);
    v.B.set(b, (v.B.get(b) || 0) + 1);
  }
  const end = (m) => {
    let x = 0, y = 0, n = 0;
    for (const [i, c] of m) { x += boxes[i][0] * c; y += boxes[i][1] * c; n += c; }
    x /= n; y /= n;
    return [...m.keys()].sort((i, j) => Math.hypot(boxes[i][0] - x, boxes[i][1] - y) - Math.hypot(boxes[j][0] - x, boxes[j][1] - y) || i - j)[0];
  };
  return [...sum.values()].filter((v) => v.n >= 2).sort((p, q) => q.n - p.n || p.from - q.from || p.to - q.to)
    .map((v, rank) => ({ ...v, a: end(v.A), b: end(v.B), z: DECK + Math.min(rank, 8) * 4, wide: 1.2 + 0.55 * Math.sqrt(v.n) }));
}

function curve(p, q, bow, steps) {
  const mx = (p[0] + q[0]) / 2 - (q[1] - p[1]) * bow, my = (p[1] + q[1]) / 2 + (q[0] - p[0]) * bow, out = [];
  for (let i = 0; i <= steps; i++) {
    const t = i / steps, u = 1 - t;
    out.push([u * u * p[0] + 2 * u * t * mx + t * t * q[0], u * u * p[1] + 2 * u * t * my + t * t * q[1]]);
  }
  return out;
}

// 高い塔にいちばん掛からない曲がり方を選ぶ(同じなら、はじめの候補)
function bend(g, A, B, z) {
  const tall = g.now.map((n, i) => [n, i]).filter(([n]) => n && n.h > 45).map(([n, i]) => {
    const [x, y] = g.at(i), [, up] = g.at(i, n.h), r = Math.max(n.w, n.d) * 0.62 * g.k;
    return [x - r, up - r / 2 - 26, x + r, y];
  });
  let best = null;
  for (const bow of [0.16, -0.16, 0.3, -0.3, 0.45, -0.45]) {
    const line = curve(A, B, bow, 28), hit = line.slice(3, -3).filter(([x, y]) => { const [u, v] = g.S(x, y, z); return tall.some((q) => u > q[0] && u < q[2] && v > q[1] && v < q[3]); }).length + Math.abs(bow) * 3;
    if (!best || hit < best[0] - 1e-9) best = [hit, line];
  }
  return best[1];
}

function drawDecks(g) {
  const { ctx, S, path, at, C, k, city, way, town, now, links, plan, sel, mine, o } = g;
  // 高架
  const lines = o.plain ? [] : viaducts(city, way, town); // 太い順
  const own = (v) => sel != null && mine.some(([a, b]) => city.buildings[a][1] === v.from && city.buildings[b][1] === v.to);
  for (const v of lines) {
    if (sel == null && lines.indexOf(v) >= 16) break; // 多すぎる街では、太い 16 組まで
    const A = plan.boxes[v.a], B = plan.boxes[v.b], line = bend(g, A, B, v.z);
    const z = line.map((_, i) => v.z * ((e) => e * e * (3 - 2 * e))(Math.min(1, i / 9, (line.length - 1 - i) / 9))); // 両端は、地面から上がる坂
    const back = lines.some((u) => u.from === v.to && u.to === v.from && u.n > v.n); // 逆向きの細いほう
    const strong = own(v), alpha = sel == null ? 0.92 : strong ? 1 : 0.1, col = back ? C.knot : C.ink;
    const edge = (s) => line.map(([x, y], i) => {
      const [p, q] = [line[Math.max(0, i - 1)], line[Math.min(line.length - 1, i + 1)]], l = Math.hypot(q[0] - p[0], q[1] - p[1]) || 1;
      return S(x - ((q[1] - p[1]) / l) * s * v.wide, y + ((q[0] - p[0]) / l) * s * v.wide, z[i]);
    });
    ctx.strokeStyle = col; ctx.lineWidth = 0.8; ctx.globalAlpha = alpha * 0.55;
    ctx.beginPath(); // 柱
    line.forEach(([x, y], i) => { if (i % 4 === 0) { ctx.moveTo(...S(x, y)); ctx.lineTo(...S(x, y, z[i])); } });
    ctx.stroke();
    const L = edge(1), R = edge(-1);
    path([...L, ...R.slice().reverse()]);
    ctx.globalAlpha = alpha * 0.8; ctx.fillStyle = strong ? C.road : C.paper; ctx.fill();
    ctx.globalAlpha = alpha; ctx.lineWidth = strong ? 2 : 1.2;
    if (back) ctx.setLineDash([6, 3]);
    path(L, false); ctx.stroke(); path(R, false); ctx.stroke(); ctx.setLineDash([]);
    const mid = line.map((p, i) => S(...p, z[i])); // 向きの矢羽
    ctx.beginPath();
    for (const i of [7, 14, 21]) {
      const [x, y] = mid[i], t = Math.atan2(mid[i + 1][1] - mid[i - 1][1], mid[i + 1][0] - mid[i - 1][0]), r = 3 + v.wide * k * 0.35;
      ctx.moveTo(x - r * Math.cos(t - 0.6), y - r * Math.sin(t - 0.6)); ctx.lineTo(x, y); ctx.lineTo(x - r * Math.cos(t + 0.6), y - r * Math.sin(t + 0.6));
    }
    ctx.lineWidth = 1.4; ctx.stroke(); ctx.globalAlpha = 1;
    if (sel == null) for (const [x, y] of mid) g.decks.push([x - v.wide * k * 0.5 - 3, y - v.wide * k * 0.4 - 3, x + v.wide * k * 0.5 + 3, y + v.wide * k * 0.4 + 3]);
    if (sel == null && v.n >= 10) g.notes.push([v.n + "本", ...mid[10]]);
  }

  // 選んだ建物の頼り合い。頼っている先=実線、頼られている=破線
  const both = pairsOf(links);
  if (sel != null) for (const [a, b] of mine) {
    const other = a === sel ? b : a, P = at(a, now[a].h), Q = at(b, now[b].h);
    const lift = Math.min(120, 18 + Math.hypot(P[0] - Q[0], P[1] - Q[1]) * 0.22), M = [(P[0] + Q[0]) / 2, (P[1] + Q[1]) / 2 - lift];
    const test = city.buildings[other][2] === 3;
    ctx.strokeStyle = both.has(b + ">" + a) ? C.knot : test ? C.test : C.ink;
    ctx.globalAlpha = test ? 0.5 : 0.9; ctx.lineWidth = a === sel ? 1.9 : 1.2;
    ctx.setLineDash(a === sel ? [] : [5, 3]);
    ctx.beginPath(); ctx.moveTo(...P); ctx.quadraticCurveTo(...M, ...Q); ctx.stroke(); ctx.setLineDash([]);
    const t = Math.atan2(Q[1] - M[1], Q[0] - M[0]);
    ctx.beginPath(); ctx.moveTo(Q[0] - 7 * Math.cos(t - 0.45), Q[1] - 7 * Math.sin(t - 0.45)); ctx.lineTo(...Q); ctx.lineTo(Q[0] - 7 * Math.cos(t + 0.45), Q[1] - 7 * Math.sin(t + 0.45)); ctx.stroke();
    ctx.globalAlpha = 1;
  }
}

OVERLAYS.push({
  key: "deps",
  title: "依存",
  ground(g) { // 配管:それぞれの建物が、同じ地区の中でいちばん強く頼る先への1本
    const { ctx, C, links, city, path, at } = g, both = pairsOf(links), best = new Map();
    for (const [a, b, n] of links) if (city.buildings[a][1] === city.buildings[b][1] && (!best.has(a) || n > best.get(a)[1])) best.set(a, [b, n]);
    ctx.globalAlpha = 0.5 * g.base; ctx.strokeStyle = C.ink; ctx.lineWidth = 0.9;
    for (const [a, [b]] of best) if (!both.has(b + ">" + a)) { path([at(a), at(b)], false); ctx.stroke(); }
    ctx.globalAlpha = 1;
  },
  above: drawDecks,
  legend: ({ mark }) => [
    [mark('<path d="M2 11H32" stroke="var(--ink)" stroke-width="1"/>'), "配管=地区の中で一番強く頼る先"],
    [mark('<path d="M2 6H32M2 11H32M8 11V20M17 11V20M26 11V20M14 6 18 8.5 14 11" stroke="var(--ink)"/>'), "高架=地区をまたぐ依存(16組まで)"],
    [mark('<path d="M2 6H32M2 11H32" stroke="var(--knot)" stroke-dasharray="6 3"/>'), "赤い破線の高架=細いほうの逆向き"],
  ],
});
