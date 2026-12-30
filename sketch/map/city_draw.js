// 街を描く。数え方と場所は Python(city.py)が決めてあり、ここでは、決まった大きさで写すだけ。
"use strict";
const DATA = JSON.parse(document.getElementById("data").textContent);
const $ = (id) => document.getElementById(id);
const KIND = ["rust", "mac", "iphone", "test", "tool"];
const KIND_NAME = ["Rust", "Swift(macOS)", "Swift(iPhone)", "試験", "道具・設計"];
const FONT = '"Hiragino Sans","Hiragino Kaku Gothic ProN","Noto Sans JP","Yu Gothic","IPAPGothic",sans-serif';
const COS = Math.cos(Math.PI / 6);
const BIG = 1000; // これ以上の行数は「大きすぎる」として、二重の輪郭で描く
const MARGIN = 8; // 地区の境は、建物からこの広さだけ外
const DECK = 20; // いちばん低い高架の高さ
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const num = (n) => n.toLocaleString("ja-JP");
const short = (p) => p.replace("(前の建物)", "").split("/").pop().replace(/\.[^.]+$/, "");

// lib.rs や mod.rs だけでは、どれか分からないので、上のフォルダを添える
function label(p, kind) {
  if (kind === 3) return short(p) + "(試験)";
  const parts = p.replace("(前の建物)", "").split("/").filter((x) => !["src", "Sources"].includes(x));
  const s = short(p);
  return ["lib", "main", "mod", "index", "Package", "build"].includes(s) && parts.length > 1 ? parts[parts.length - 2] + "/" + s : s;
}

function colors() {
  const css = getComputedStyle(document.documentElement);
  return Object.fromEntries(["paper", "land", "road", "ink", "soft", "line", "rust", "mac", "iphone", "test", "tool", "knot"].map((k) => [k, css.getPropertyValue("--" + k).trim()]));
}

// 変わった所だけの列 [[時点, 値…]] から、時点 t のものを引く
function pick(runs, t) {
  let got = null;
  for (const r of runs) {
    if (r[0] > t) break;
    got = r;
  }
  return got && got.length > 1 && got[1] !== null ? got : null;
}

// ある時点の街。建物ごとに {行, 頼られている数, …}、頼り合いは [頼る側, 頼られる側, 回数]
function townAt(city, t) {
  const now = city.buildings.map((b) => {
    const s = pick(b[3], t);
    return s && { code: s[1], used: s[2], items: s[3], ring: s[4], uses: s[5], w: s[6], d: s[7], h: s[8] };
  });
  const links = [];
  for (const [a, b, runs] of city.links) {
    const r = pick(runs, t);
    if (r && now[a] && now[b]) links.push([a, b, r[1]]);
  }
  return { now, links, t };
}

const iso = (x, y, z = 0) => [(x - y) * COS, (x + y) * 0.5 - z];

function corners(x, y, a, w, d) {
  const c = Math.cos(a), s = Math.sin(a), p = w / 2, q = d / 2;
  return [[-p, -q], [p, -q], [p, q], [-p, q]].map(([i, j]) => [x + i * c - j * s, y + i * s + j * c]);
}

// 全部の時点を通した広がり。時間を動かしても、縮尺と場所が動かない
function extent(city, way) {
  let x0 = 1e9, x1 = -1e9, y0 = 1e9, y1 = -1e9;
  city.plans[way].boxes.forEach((b, i) => {
    const h = Math.max(...city.buildings[i][3].map((s) => s[8] || 0));
    for (const [x, y] of corners(...b)) for (const z of [0, h]) {
      const [u, v] = iso(x, y, z);
      x0 = Math.min(x0, u); x1 = Math.max(x1, u); y0 = Math.min(y0, v); y1 = Math.max(y1, v);
    }
  });
  return [x0 - 10, y0 - 6, x1 + 10, y1 + 10];
}

// 地区の形:それぞれの升を、いちばん近い建物の地区のものとし、建物から MARGIN より遠い所は空き地にする
const landCache = new Map();
function lands(city, way, town) {
  const alive = town.now.map((n, i) => (n ? i : -1)).filter((i) => i >= 0);
  const key = city.name + way + alive.join();
  if (landCache.has(key)) return landCache.get(key);
  const C = 2.5, boxes = city.plans[way].boxes, cells = new Map();
  for (const i of alive) {
    const [x, y, a, w, d] = boxes[i], c = Math.cos(a), s = Math.sin(a), r = Math.hypot(w, d) / 2 + MARGIN;
    for (let gx = Math.floor((x - r) / C); gx <= (x + r) / C; gx++) for (let gy = Math.floor((y - r) / C); gy <= (y + r) / C; gy++) {
      const px = gx * C - x, py = gy * C - y;
      const u = Math.max(0, Math.abs(px * c + py * s) - w / 2), v = Math.max(0, Math.abs(-px * s + py * c) - d / 2), far = Math.hypot(u, v);
      if (far > MARGIN) continue;
      const k = gx * 4096 + gy, old = cells.get(k);
      if (!old || far < old[0]) cells.set(k, [far, city.buildings[i][1]]);
    }
  }
  // 境の線をつないで輪にする
  const next = new Map();
  for (const [k, [, dist]] of cells) {
    const gy = ((k % 4096) + 4096 + 2048) % 4096 - 2048, gx = (k - gy) / 4096;
    const same = (a, b) => cells.get(a * 4096 + b)?.[1] === dist;
    const put = (a, b, c, d) => {
      const m = dist + ":" + a + ":" + b;
      if (!next.has(m)) next.set(m, []);
      next.get(m).push([c, d]);
    };
    if (!same(gx, gy - 1)) put(gx, gy, gx + 1, gy);
    if (!same(gx + 1, gy)) put(gx + 1, gy, gx + 1, gy + 1);
    if (!same(gx, gy + 1)) put(gx + 1, gy + 1, gx, gy + 1);
    if (!same(gx - 1, gy)) put(gx, gy + 1, gx, gy);
  }
  const out = [];
  for (const start of [...next.keys()]) {
    while (next.get(start)?.length) {
      const [dist, a, b] = start.split(":").map(Number);
      const loop = [];
      let x = a, y = b;
      do {
        loop.push([x, y]);
        const to = next.get(dist + ":" + x + ":" + y);
        if (!to || !to.length) break;
        [x, y] = to.pop();
      } while (x !== a || y !== b);
      let pts = loop.filter((_, i) => i % 3 === 0).map(([p, q]) => [(p - 0.5) * C, (q - 0.5) * C]);
      if (pts.length < 4) continue;
      for (let r = 0; r < 2; r++) pts = pts.flatMap(([p, q], i) => {
        const [u, v] = pts[(i + 1) % pts.length];
        return [[p * 0.75 + u * 0.25, q * 0.75 + v * 0.25], [p * 0.25 + u * 0.75, q * 0.25 + v * 0.75]];
      });
      let area = 0;
      pts.forEach(([p, q], i) => { const [u, v] = pts[(i + 1) % pts.length]; area += p * v - u * q; });
      out.push({ district: dist, pts, area: area / 2 });
    }
  }
  landCache.set(key, out);
  return out;
}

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

/** 街を1枚描く。戻り値は、押した所を調べるための輪郭 */
function drawCity(ctx, W, H, city, way, town, o) {
  const C = o.colors, plan = city.plans[way], { now, links } = town, k = o.scale;
  const S = (x, y, z = 0) => { const [u, v] = iso(x, y, z); return [u * k + o.ox, v * k + o.oy]; };
  const path = (pts, close = true) => { ctx.beginPath(); pts.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y))); if (close) ctx.closePath(); };
  const text = (s, x, y, size, color, weight = "") => {
    ctx.font = `${weight} ${size}px ${FONT}`;
    ctx.lineJoin = "round"; ctx.lineWidth = 4; ctx.strokeStyle = C.paper;
    ctx.strokeText(s, x, y);
    ctx.fillStyle = color;
    ctx.fillText(s, x, y);
  };
  ctx.lineJoin = "round";
  const sel = o.sel != null && now[o.sel] ? o.sel : null;
  const mine = sel == null ? [] : links.filter(([a, b]) => a === sel || b === sel);
  const friends = new Set(mine.flatMap(([a, b]) => [a, b]));
  if (sel != null) friends.add(sel);
  const fade = (i) => (sel == null || friends.has(i) ? 1 : 0.22);
  const base = sel == null ? 1 : 0.35;

  // 土地
  const land = lands(city, way, town);
  for (const [dz, fill, stroke] of [[-2.2, C.road, C.line], [0, C.land, C.line]]) for (const l of land) {
    if (l.area < 0) continue;
    path(l.pts.map(([x, y]) => S(x, y, dz)));
    ctx.fillStyle = fill; ctx.fill();
    ctx.globalAlpha = 0.9; ctx.lineWidth = 1; ctx.strokeStyle = stroke; ctx.stroke(); ctx.globalAlpha = 1;
  }

  // 通り(その通りに面した建物が建ってから、現れる)
  const roads = plan.roads.filter((r) => city.buildings[r[5]][3][0][0] <= town.t);
  const quads = roads.map((r) => corners(r[0], r[1], r[2], r[3] + 1.5, r[4]).map((p) => S(...p)));
  ctx.strokeStyle = C.line; ctx.lineWidth = 2;
  for (const q of quads) { path(q); ctx.stroke(); }
  ctx.fillStyle = C.road;
  for (const q of quads) { path(q); ctx.fill(); }

  // 配管:それぞれの建物が、同じ地区の中でいちばん強く頼る先への1本。互いに頼り合う組は、赤い二重線
  const both = new Set(links.map(([a, b]) => a + ">" + b)), best = new Map();
  for (const [a, b, n] of links) if (city.buildings[a][1] === city.buildings[b][1] && (!best.has(a) || n > best.get(a)[1])) best.set(a, [b, n]);
  const at = (i, z = 0) => S(plan.boxes[i][0], plan.boxes[i][1], z);
  ctx.globalAlpha = 0.5 * base; ctx.strokeStyle = C.ink; ctx.lineWidth = 0.9;
  for (const [a, [b]] of best) if (!both.has(b + ">" + a)) { path([at(a), at(b)], false); ctx.stroke(); }
  for (const [a, b] of links) if (a < b && both.has(b + ">" + a) && city.buildings[a][2] < 3 && city.buildings[b][2] < 3) {
    path([at(a), at(b)], false);
    ctx.globalAlpha = 0.55 * base; ctx.strokeStyle = C.knot; ctx.lineWidth = 3; ctx.stroke();
    ctx.globalAlpha = 1; ctx.strokeStyle = C.land; ctx.lineWidth = 1.2; ctx.stroke();
  }
  ctx.globalAlpha = 1;

  // 建物
  const hits = [];
  for (const i of plan.order) {
    const n = now[i], [x, y, a, lw, ld] = plan.boxes[i];
    if (!n) {
      if (city.buildings[i][3][0][0] < town.t) { // 無くなった建物の跡地
        path(corners(x, y, a, lw, ld).map((p) => S(...p)));
        ctx.setLineDash([3, 3]); ctx.strokeStyle = C.line; ctx.lineWidth = 1; ctx.stroke(); ctx.setLineDash([]);
      }
      continue;
    }
    const h = n.h * (o.rise ? o.rise(i) : 1), kind = city.buildings[i][2], ink = C[KIND[kind]], f = fade(i);
    const g = corners(x, y, a, n.w, n.d), low = g.map((p) => S(...p)), top = g.map((p) => S(p[0], p[1], h));
    const faces = [0, 1, 2, 3].map((e) => [e, (e + 1) % 4]);
    const front = faces.filter(([p, q]) => (g[q][1] - g[p][1]) - (g[q][0] - g[p][0]) > 0);
    const back = faces.filter((e) => !front.includes(e));
    ctx.globalAlpha = 0.25 * f; ctx.strokeStyle = ink; ctx.lineWidth = 0.7; // 透けて見える、奥の辺
    for (const [p, q] of back) { path([low[p], low[q]], false); ctx.stroke(); }
    const rim = 2 * (n.w + n.d), cols = n.items / 2, floors = Math.round(n.h / city.floor);
    front.forEach(([p, q], side) => {
      const wall = [low[p], low[q], top[q], top[p]];
      path(wall);
      ctx.globalAlpha = 0.66 * f; ctx.fillStyle = C.land; ctx.fill();
      ctx.globalAlpha = (side ? 0.05 : 0.13) * f; ctx.fillStyle = ink; ctx.fill();
      ctx.strokeStyle = ink;
      const mix = (A, B, t) => [A[0] + (B[0] - A[0]) * t, A[1] + (B[1] - A[1]) * t];
      ctx.beginPath(); ctx.lineWidth = 0.6; ctx.globalAlpha = 0.42 * f; // 階の線
      for (let r = 1; r < floors; r++) if (r % 10) { const u = mix(low[p], top[p], r / floors), v = mix(low[q], top[q], r / floors); ctx.moveTo(...u); ctx.lineTo(...v); }
      const len = Math.hypot(g[p][0] - g[q][0], g[p][1] - g[q][1]), m = Math.round((cols * len) / rim); // 柱の線
      for (let c = 1; c < m; c++) { ctx.moveTo(...mix(low[p], low[q], c / m)); ctx.lineTo(...mix(top[p], top[q], c / m)); }
      ctx.stroke();
      ctx.beginPath(); ctx.lineWidth = 1.3; ctx.globalAlpha = 0.9 * f;
      for (let r = 10; r < floors; r += 10) { ctx.moveTo(...mix(low[p], top[p], r / floors)); ctx.lineTo(...mix(low[q], top[q], r / floors)); }
      ctx.stroke();
      path(wall); ctx.lineWidth = n.code >= BIG ? 2 : 1; ctx.globalAlpha = f; ctx.stroke();
    });
    // 屋根
    path(top);
    ctx.globalAlpha = 0.86 * f; ctx.fillStyle = C.land; ctx.fill();
    ctx.globalAlpha = f;
    if (n.ring) { // 循環の中:斜線。10 より大きい循環は、詰めて引く
      ctx.save(); ctx.clip();
      ctx.strokeStyle = C.knot; ctx.lineWidth = n.ring >= 10 ? 1.1 : 0.8;
      const xs = top.map((p) => p[0]), ys = top.map((p) => p[1]), x0 = Math.min(...xs), x1 = Math.max(...xs), y0 = Math.min(...ys), y1 = Math.max(...ys);
      ctx.beginPath();
      const gap = n.ring >= 10 ? 4 : 8;
      for (let c = Math.ceil((x0 + y0) / gap) * gap; c < x1 + y1; c += gap) { ctx.moveTo(c - y0, y0); ctx.lineTo(c - y1, y1); }
      ctx.stroke(); ctx.restore();
    }
    ctx.strokeStyle = ink; ctx.lineWidth = n.code >= BIG ? 2.6 : 1.2;
    if (kind === 3) ctx.setLineDash([4, 2.5]);
    path(top); ctx.stroke(); ctx.setLineDash([]);
    const roof = (w, d) => corners(x, y, a, w, d).map((p) => S(p[0], p[1], h));
    ctx.lineWidth = 1;
    if (n.code >= BIG) { path(roof(n.w - 5, n.d - 5)); ctx.stroke(); }
    if (kind === 1) { const r = roof(n.w, 0); path([r[0], r[1]], false); ctx.stroke(); } // 棟の線
    if (kind === 2) { const r = roof(n.w * 0.45, n.d * 0.45); path(r); ctx.fillStyle = C.land; ctx.fill(); ctx.stroke(); } // 天窓
    if (kind === 4) { path([top[0], top[2]], false); ctx.stroke(); path([top[1], top[3]], false); ctx.stroke(); } // 筋交い
    ctx.globalAlpha = 1;
    hits.push([i, [...front.map(([p, q]) => [low[p], low[q], top[q], top[p]]), top]]);
  }

  if (sel != null) { // 手前の建物に隠れていても、選んだものの輪郭は見せる
    const [x, y, a] = plan.boxes[sel], n = now[sel], g = corners(x, y, a, n.w, n.d);
    ctx.strokeStyle = C.ink; ctx.lineWidth = 2; ctx.setLineDash([2, 3]);
    g.forEach((p) => { path([S(...p), S(...p, n.h)], false); ctx.stroke(); });
    path(g.map((p) => S(...p))); ctx.stroke(); ctx.setLineDash([]);
    path(g.map((p) => S(...p, n.h))); ctx.lineWidth = 3.5; ctx.stroke();
  }

  // 高架
  const lines = o.plain ? [] : viaducts(city, way, town); // 太い順
  const taken = []; // 文字の置き場所
  const own = (v) => sel != null && mine.some(([a, b]) => city.buildings[a][1] === v.from && city.buildings[b][1] === v.to);
  const flows = [];
  for (const v of lines) {
    if (sel == null && lines.indexOf(v) >= 16) break; // 多すぎる街では、太い 16 組まで
    const A = plan.boxes[v.a], B = plan.boxes[v.b], line = curve(A, B, 0.16, 28);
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
    if (sel == null && v.n >= 10) flows.push([v, mid[10]]);
  }

  // 選んだ建物の頼り合い。頼っている先=実線、頼られている=破線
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

  // 文字。重なる所と、はみ出す所には置かない
  const blocked = o.blocked || [];
  const room = (r) => r[0] > 6 && r[1] > 6 && r[2] < W - 6 && r[3] < H - 6 && ![...taken, ...blocked].some((q) => r[0] < q[2] && q[0] < r[2] && r[1] < q[3] && q[1] < r[3]);
  const onRoof = (r) => { // 建物に掛かるか(四隅・辺・真ん中の点で見る)
    for (const fx of [0, 0.25, 0.5, 0.75, 1]) for (const fy of [0, 0.5, 1]) {
      const p = [r[0] + (r[2] - r[0]) * fx, r[1] + (r[3] - r[1]) * fy];
      if (hits.some(([, polys]) => polys.some((q) => inside(p, q)))) return true;
    }
    return false;
  };
  const put = (s, x, y, size, color, spots, weight = "", plate = false) => {
    ctx.font = `${weight} ${size}px ${FONT}`;
    const w = ctx.measureText(s).width;
    for (const [dx, dy] of spots) {
      const r = [x + dx - w / 2 - 4, y + dy - size, x + dx + w / 2 + 4, y + dy + 5];
      if (!room(r) || (plate === "open" && onRoof(r))) continue;
      taken.push(r);
      if (Math.hypot(dx, dy) > 16) { // 離して置いたら、引き出し線
        ctx.strokeStyle = C.ink; ctx.lineWidth = 0.9;
        path([[x, y], [x + dx, dy < 0 ? y + dy + 5 : y + dy - size]], false); ctx.stroke();
      }
      if (plate) { // 地区の名札
        ctx.fillStyle = C.paper; ctx.fillRect(r[0], r[1], w + 8, size + 5);
        ctx.strokeStyle = C.line; ctx.lineWidth = 1; ctx.strokeRect(r[0], r[1], w + 8, size + 5);
      }
      text(s, x + dx - w / 2, y + dy, size, color, weight);
      return true;
    }
    return false;
  };
  const around = [[0, -8], [0, -24], [34, -20], [-34, -20], [0, -42], [60, -34], [-60, -34], [0, -62], [80, -56], [-80, -56], [0, -86], [100, -80], [-100, -80]];
  const roofAt = (i) => { const [x, y] = plan.boxes[i]; return S(x, y, now[i].h); };
  const score = (i) => Math.max(now[i].code / BIG, now[i].used / 20);
  let named = hits.map((x) => x[0]).filter((i) => score(i) >= 1).sort((p, q) => score(q) - score(p) || p - q).slice(0, o.names ?? 16);
  if (sel != null) {
    const strength = new Map();
    for (const [a, b, n] of mine) { const j = a === sel ? b : a; if (city.buildings[j][2] !== 3) strength.set(j, (strength.get(j) || 0) + n); }
    named = [sel, ...[...strength].sort((p, q) => q[1] - p[1] || p[0] - q[0]).slice(0, 12).map((e) => e[0]).filter((j) => j !== sel)];
  }
  for (const i of named) put(label(city.buildings[i][0], city.buildings[i][2]), ...roofAt(i), i === sel ? 19 : 15, C.ink, around, "bold");
  for (const [v, [x, y]] of flows) put(v.n + "本", x, y, 14, C.ink, [[0, 5], [0, -12], [0, 20], [26, 5], [-26, 5]], "bold", true);
  if (sel == null) {
    const mass = new Map();
    now.forEach((n, i) => { if (n) { const d = city.buildings[i][1], m = mass.get(d) || [0, 0]; mass.set(d, [m[0] + 1, m[1] + n.code]); } });
    const main = new Map();
    for (const l of land) if (!main.has(l.district) || l.area > main.get(l.district).area) main.set(l.district, l);
    for (const [d, l] of [...main].sort((p, q) => mass.get(q[0])[1] - mass.get(p[0])[1])) {
      if (mass.get(d)[0] < (o.least ?? 3) && (o.least || mass.get(d)[1] < 1500)) continue;
      // 境のうち、手前の縁から順に、空いている所へ
      const rim = l.pts.map((p) => S(...p)).sort((p, q) => q[1] - p[1]);
      const s = city.districts[d][0] + " 地区";
      // はじめは建物に掛からない所を探し、無ければ、掛かってもよいことにする
      const spots = [[0, 20], [40, 18], [-40, 18], [0, 34], [60, 6], [-60, 6]];
      ["open", true].some((plate) => rim.some((p, i) => i % 4 === 0 && put(s, ...p, 14, C.ink, spots, "", plate)));
    }
  }
  return hits;
}

function inside([x, y], poly) {
  let sign = 0;
  for (let i = 0; i < poly.length; i++) {
    const [ax, ay] = poly[i], [bx, by] = poly[(i + 1) % poly.length], c = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
    if (c && sign && c > 0 !== sign > 0) return false;
    if (c) sign = c;
  }
  return true;
}

function prepare(canvas) {
  const r = canvas.getBoundingClientRect(), dpr = window.devicePixelRatio || 1;
  canvas.width = Math.round(r.width * dpr); canvas.height = Math.round(r.height * dpr);
  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, r.width, r.height);
  return [ctx, r.width, r.height];
}

function fit(city, way, W, H, pad) {
  const [x0, y0, x1, y1] = extent(city, way);
  const scale = Math.min((W - pad[1] - pad[3]) / (x1 - x0), (H - pad[0] - pad[2]) / (y1 - y0));
  return { scale, ox: pad[3] + (W - pad[1] - pad[3] - (x1 + x0) * scale) / 2, oy: pad[0] + (H - pad[0] - pad[2] - (y1 + y0) * scale) / 2 };
}

const want = new URLSearchParams(location.hash.slice(1));
if (want.get("theme") === "dark") document.documentElement.dataset.theme = "dark";
if (DATA.panels) panels(); else sheet();

// ---------------------------------------------------------------- 比べの版

function panels() {
  const box = document.createElement("main");
  box.id = "panels";
  $("sheet").replaceWith(box);
  const ways = DATA.panels === "ways", first = DATA.cities[0];
  const list = ways ? Object.keys(first.plans).map((w) => [first, w]) : DATA.cities.map((c) => [c, Object.keys(c.plans)[0]]);
  const views = list.map(([city, way], i) => {
    const fig = document.createElement("figure"), cv = document.createElement("canvas"), cap = document.createElement("figcaption"), b = document.createElement("b");
    const s = city.plans[way].score, m = city.marks[city.marks.length - 1];
    b.textContent = ways ? (way === "grid" ? "" : "案" + (i + 1) + " ") + city.plans[way].title : city.name;
    cap.append(b, ways ? `引き合う組の近さ ${s.near.toFixed(2)}(小さいほど近い)` : `${num(m[3])} 棟・${num(m[4])} 行`, document.createElement("br"),
      ways ? `近い5軒のうち、つながりあり ${Math.round(s.kin * 100)}%・屋根が全部隠れる ${s.hidden} 棟` : `いちばん大きい循環 ${m[6]} 棟`);
    fig.append(cv, cap);
    box.append(fig);
    return [cv, city, way, cap];
  });
  if (ways) { // 3案を大きく、碁盤の目を小さく
    box.style.gridTemplateColumns = "1fr 1fr";
    box.style.gridTemplateRows = "1fr 1fr";
  } else box.style.gridTemplateColumns = `repeat(${list.length}, 1fr)`;
  const views2 = views.map(([cv, city, way, cap]) => {
    const [ctx, W, H] = prepare(cv);
    const f = fit(city, way, W, H, way === "grid" ? [H * 0.22, W * 0.18, H * 0.08, W * 0.18] : [70, 16, 16, 16]);
    return [ctx, W, H, city, way, cap, f];
  });
  const same = Math.min(...views2.map((v) => v[6].scale));
  for (const [ctx, W, H, city, way, cap, f] of views2) {
    const k = ways ? f.scale : same;
    const view = { scale: k, ox: W / 2 + (f.ox - W / 2) * (k / f.scale), oy: H / 2 + (f.oy - H / 2) * (k / f.scale) };
    drawCity(ctx, W, H, city, way, townAt(city, city.marks.length - 1), { ...view, colors: colors(), names: way === "grid" ? 0 : 7, plain: true, least: 7, blocked: [[0, 0, cap.offsetWidth + 4, cap.offsetHeight + 4]] });
  }
}

// ---------------------------------------------------------------- 1枚の図面

function sheet() {
  const city = DATA.cities[0], end = city.marks.length - 1, view = $("view");
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const known = (name) => { const i = city.buildings.findIndex((b) => b[0] === name || label(b[0]) === name); return i < 0 ? null : i; };
  let way = want.get("way") in city.plans ? want.get("way") : Object.keys(city.plans)[0];
  let t = want.has("t") ? clamp(+want.get("t") || 0, 0, end) : end;
  let sel = want.has("sel") ? known(want.get("sel")) : null, hover = null;
  let zoom = 1, panX = 0, panY = 0, hits = [], town, timer = null, rise = null, queued = false;
  if (want.has("shot")) document.body.classList.add("shot");

  const mark = (inner) => `<svg width="34" height="22" viewBox="0 0 34 22" fill="none" stroke-width="1.4" aria-hidden="true">${inner}</svg>`;
  const tile = (c, more = "", dash = "") => mark(`<path d="M17 3 31 11 17 19 3 11Z" stroke="var(--${c})" ${dash} fill="var(--land)"/>${more}`);
  const roofs = [
    tile("rust"),
    tile("mac", '<path d="M10 7 24 15" stroke="var(--mac)"/>'),
    tile("iphone", '<path d="M17 7.4 23.3 11 17 14.6 10.7 11Z" stroke="var(--iphone)"/>'),
    tile("test", "", 'stroke-dasharray="4 2.5"'),
    tile("tool", '<path d="M3 11H31M17 3V19" stroke="var(--tool)"/>'),
  ];
  const hatch = (g) => { let s = ""; for (let c = 8; c < 48; c += g) s += `M${c} -4 ${c - 26} 22`; return `<path d="${s}" stroke="var(--knot)" stroke-width="1.1" clip-path="url(#roof)"/>`; };
  const rows = [
    ...city.kinds.map((k) => [roofs[k], KIND_NAME[k]]),
    [mark('<path d="M3 13 17 20 31 13M3 13 17 6 31 13" stroke="var(--ink)"/>'), "底の広さ=行数(試験を除く)"],
    [mark('<path d="M9 2V20H25V2ZM9 8H25M9 14H25" stroke="var(--ink)"/>'), "階の数=頼られている数+1"],
    [mark('<path d="M5 6V18H29V6ZM11 6V18M17 6V18M23 6V18" stroke="var(--ink)"/>'), "柱の線=関数と型(2つで1本)"],
    [tile("ink", '<path d="M17 6 26 11 17 16 8 11Z" stroke="var(--ink)"/>'), "二重の輪郭=1,000行以上"],
    [mark('<defs><clipPath id="roof"><path d="M17 3 31 11 17 19 3 11Z"/></clipPath></defs>' + hatch(4) + '<path d="M17 3 31 11 17 19 3 11Z" stroke="var(--ink)"/>'), "赤い斜線=循環の中(粗い=9棟まで)"],
    [mark('<path d="M2 11H32" stroke="var(--knot)" stroke-width="4"/><path d="M2 11H32" stroke="var(--land)" stroke-width="1.6"/>'), "赤い二重線=互いに頼り合う組"],
    [mark('<path d="M2 11H32" stroke="var(--ink)" stroke-width="1"/>'), "配管=地区の中で一番強く頼る先"],
    [mark('<path d="M2 6H32M2 11H32M8 11V20M17 11V20M26 11V20M14 6 18 8.5 14 11" stroke="var(--ink)"/>'), "高架=地区をまたぐ依存(16組まで)"],
    [mark('<path d="M2 6H32M2 11H32" stroke="var(--knot)" stroke-dasharray="6 3"/>'), "赤い破線の高架=細いほうの逆向き"],
  ];
  $("legend").innerHTML = "<h2>凡例</h2><ul>" + rows.map(([s, w]) => `<li>${s}<span>${w}</span></li>`).join("") + "</ul>";

  $("slider").max = end;
  if (!end) { $("play").hidden = true; $("time").style.visibility = "hidden"; }
  for (const w of Object.keys(city.plans)) $("way").append(new Option(city.plans[w].title, w));
  $("way").value = way;
  if (Object.keys(city.plans).length < 2) $("wayLabel").hidden = true;

  function block() {
    const m = city.marks[t], s = city.plans[way].score, dark = document.documentElement.dataset.theme === "dark";
    const unit = Math.sqrt(1000) * current().scale > 90 ? 100 : 1000, side = Math.sqrt(unit) * current().scale, u = side * COS, v = side / 2;
    const a = (s.north * Math.PI) / 180, [nx, ny] = iso(Math.cos(a), Math.sin(a)), l = 27 / Math.hypot(nx, ny), X = nx * l, Y = ny * l, r = Math.atan2(Y, X);
    const head = [r + 2.7, r - 2.7].map((q) => `L${(X + 10 * Math.cos(q)).toFixed(1)} ${(Y + 10 * Math.sin(q)).toFixed(1)}`);
    $("block").innerHTML = `<h1></h1><dl><div><dt>建物</dt><dd>${num(m[3])}</dd></div><div><dt>行</dt><dd>${num(m[4])}</dd></div><div><dt>一番大きい循環</dt><dd>${num(m[6])} 棟</dd></div></dl>
      <div id="marks"><div>縮尺 ${num(unit)} 行の広さ<svg width="${Math.ceil(2 * u + 4)}" height="${Math.ceil(2 * v + 4)}" aria-hidden="true"><path d="M${u + 2} 2 ${2 * u + 2} ${v + 2} ${u + 2} ${2 * v + 2} 2 ${v + 2}Z" fill="none" stroke="var(--ink)" stroke-width="1.4"/></svg></div>
      <div>方位 先が頼られる側<svg width="80" height="66" viewBox="-40 -33 80 66" aria-hidden="true"><ellipse rx="36" ry="21" fill="none" stroke="var(--line)"/><path d="M${-X} ${-Y} ${X} ${Y}" stroke="var(--ink)" stroke-width="1.6"/><path d="M${X} ${Y}${head[0]}${head[1]}Z" fill="var(--ink)"/></svg>そろい方 ${s.pull.toFixed(2)}(最大 1)</div></div>`;
    const h1 = $("block").querySelector("h1"), sm = document.createElement("small");
    h1.textContent = city.name + " の街並み";
    sm.textContent = `${m[0]}・${m[1]}・並べ方「${city.plans[way].title}」`;
    h1.append(sm);
    $("theme").textContent = dark ? "明るい紙" : "暗い紙";
  }

  function info() {
    const i = hover ?? sel, box = $("info");
    if (i == null || !town.now[i]) { box.hidden = true; return; }
    const n = town.now[i], b = city.buildings[i];
    const out = town.links.filter((l) => l[0] === i).sort((p, q) => q[2] - p[2]), into = town.links.filter((l) => l[1] === i);
    const tests = into.filter((l) => city.buildings[l[0]][2] === 3).length;
    const row = (k, v) => `<tr><td>${k}</td><td>${v}</td></tr>`;
    box.innerHTML = `<h2></h2><p></p><table>${row("行数", num(n.code))}${row("頼られている数", n.used + (tests ? `(ほかに試験 ${tests})` : ""))}${row("頼っている数", out.length)}${row("中の関数と型", n.items)}${row("循環", n.ring ? n.ring + " 棟の輪の中" : "外")}</table>${out.length ? "<h3>頼っている先(名前が出てくる回数)</h3><ul></ul>" : ""}`;
    box.querySelector("h2").textContent = b[0].split("/").pop();
    box.querySelector("p").textContent = `${b[0]}・${KIND_NAME[b[2]]}`;
    for (const [, j, c] of out.slice(0, 6)) { const li = document.createElement("li"); li.textContent = `${label(city.buildings[j][0])}(${c})`; box.querySelector("ul").append(li); }
    if (out.length > 6) { const li = document.createElement("li"); li.textContent = `ほか ${out.length - 6}`; box.querySelector("ul").append(li); }
    box.hidden = false;
    // 右上か、凡例の隣か。建物を隠すのが少ないほうへ
    if (innerWidth > 1080) {
      const W = view.clientWidth, w = box.offsetWidth, h = box.offsetHeight, L = $("legend").offsetWidth - 2, v = current();
      const cover = (x0) => city.plans[way].boxes.filter((b, j) => { const n = town.now[j]; if (!n) return false; return [0, n.h / 2, n.h].some((z) => { const [p, q] = iso(b[0], b[1], z), x = p * v.scale + v.ox, y = q * v.scale + v.oy; return x > x0 - 20 && x < x0 + w + 20 && y < h + 20; }); }).length;
      const left = cover(L) < cover(W - w);
      box.style.left = left ? L + "px" : "auto";
      box.style.right = left ? "auto" : "-1px";
    }
  }

  function when() {
    const m = city.marks[t], b = document.createElement("b"), s = document.createElement("span");
    b.textContent = m[1];
    s.textContent = m[2]; s.title = m[2];
    $("when").replaceChildren(b, `  ${t + 1}/${end + 1} 点め`, s);
    $("slider").value = t;
    $("slider").setAttribute("aria-valuetext", `${m[1]} 建物 ${m[3]}`);
    const [ctx, W, H] = prepare($("graph")), C = colors(), top = Math.max(...city.marks.map((x) => x[4])), step = end ? (W - 16) / end : 0;
    ctx.fillStyle = C.line;
    city.marks.forEach((x, i) => { ctx.globalAlpha = i === t ? 1 : 0.45; ctx.fillStyle = i === t ? C.ink : C.line; const h = (H - 2) * (x[4] / top); ctx.fillRect(8 + i * step - 3, H - h, 6, h); });
  }

  // 凡例・題字欄・物差しを避けて、いちばん大きく入る縮尺と場所を探す
  const fits = new Map();
  function best(W, H) {
    const holes = [$("legend"), $("block")].map((b) => [b.offsetWidth + 14, b.offsetHeight + 14]);
    const key = [way, W, H, holes].join();
    if (fits.has(key)) return fits.get(key);
    const pts = city.plans[way].boxes.flatMap((b, i) => {
      const h = Math.max(...city.buildings[i][3].map((s) => s[8] || 0));
      return corners(b[0], b[1], b[2], b[3] + 12, b[4] + 12).flatMap(([x, y]) => [iso(x, y), iso(x, y, h)]);
    });
    const [x0, y0, x1, y1] = extent(city, way), full = Math.min((W - 30) / (x1 - x0), (H - 60) / (y1 - y0));
    for (let s = 1; s > 0.3; s -= 0.02) {
      const scale = full * s, sx = W - (x1 - x0) * scale, sy = H - (y1 - y0) * scale;
      for (const j of [5, 4, 6, 3, 7, 2, 8, 1, 9]) for (const i of [5, 6, 4, 7, 3, 8, 2, 9, 1]) {
        const ox = (sx * i) / 10 - x0 * scale, oy = (sy * j) / 10 - y0 * scale;
        if (pts.every(([u, v]) => {
          const x = u * scale + ox, y = v * scale + oy;
          return !(x < holes[0][0] && y < holes[0][1]) && !(x > W - holes[1][0] && y > H - holes[1][1]) && !(x < 104 && y > H * 0.55) && y > 26;
        })) { fits.set(key, { scale, ox, oy }); return fits.get(key); }
      }
    }
    return fit(city, way, W, H, [30, 40, 24, 110]);
  }

  function current() {
    const r = view.getBoundingClientRect(), wide = innerWidth > 1080, H = r.height, W = r.width;
    const f = wide ? best(W, H) : fit(city, way, W, H, [24, 12, 12, 60]);
    return { scale: f.scale * zoom, ox: W / 2 + (f.ox - W / 2) * zoom + panX, oy: H / 2 + (f.oy - H / 2) * zoom + panY };
  }

  function ruler(ctx, H, k, C) { // 階の高さの物差し
    const x = 34, y0 = H - 30, most = Math.max(...city.buildings.flatMap((b) => b[3].map((s) => s[2] || 0))), top = Math.min(Math.ceil(most / 10) * 10, Math.floor((y0 - $("legend").offsetHeight - 40) / (city.floor * k) / 10) * 10);
    if (top < 10) return;
    ctx.strokeStyle = C.ink; ctx.lineWidth = 1.2; ctx.fillStyle = C.ink; ctx.font = `14px ${FONT}`;
    ctx.beginPath(); ctx.moveTo(x, y0); ctx.lineTo(x, y0 - (top + 1) * city.floor * k);
    for (let n = 0; n <= top; n += n < 10 && city.floor * k * 5 > 14 ? 5 : 10) {
      const y = y0 - (n + 1) * city.floor * k;
      ctx.moveTo(x - 5, y); ctx.lineTo(x + 7, y);
      ctx.fillText(String(n), x + 12, y + 5);
    }
    ctx.moveTo(x - 5, y0); ctx.lineTo(x + 7, y0);
    ctx.stroke();
    ctx.fillText("頼られている数", x - 14, y0 - (top + 1) * city.floor * k - 14);
  }

  function draw() {
    queued = false;
    const [ctx, W, H] = prepare(view), C = colors(), v = current(), f = view.getBoundingClientRect();
    const blocked = [...document.querySelectorAll(".box")].filter((b) => !b.hidden && getComputedStyle(b).position === "absolute").map((b) => { const r = b.getBoundingClientRect(); return [r.left - f.left - 4, r.top - f.top - 4, r.right - f.left + 4, r.bottom - f.top + 4]; });
    blocked.push([0, H * 0.5, 96, H]);
    hits = drawCity(ctx, W, H, city, way, town, { ...v, colors: C, sel: sel ?? hover, blocked, rise, names: W < 700 ? 5 : 16 });
    ruler(ctx, H, v.scale, C);
  }
  const redraw = () => { if (!queued) { queued = true; requestAnimationFrame(draw); } };

  function go(next, moved) {
    const old = town;
    t = clamp(next, 0, end);
    town = townAt(city, t);
    const pickBox = $("pick"), groups = new Map();
    pickBox.replaceChildren(new Option("(選ばない)", ""));
    town.now.forEach((n, i) => { if (n) { const d = city.buildings[i][1]; if (!groups.has(d)) groups.set(d, []); groups.get(d).push(i); } });
    for (const [d, list] of groups) {
      const g = document.createElement("optgroup");
      g.label = city.districts[d][1];
      for (const i of list) g.append(new Option(`${label(city.buildings[i][0])}(${num(town.now[i].code)}行)`, i));
      pickBox.append(g);
    }
    pickBox.value = sel != null && town.now[sel] ? sel : "";
    rise = null;
    if (moved && old && !calm.matches) { // 高さが、前の値から今の値へ伸びる
      const from = performance.now(), was = old.now.map((n, i) => (town.now[i] ? (n ? n.h : 0) / town.now[i].h : 1));
      const grow = () => {
        const p = Math.min(1, (performance.now() - from) / 320), e = 1 - (1 - p) ** 3;
        rise = p < 1 ? (i) => was[i] + (1 - was[i]) * e : null;
        redraw();
        if (p < 1) requestAnimationFrame(grow);
      };
      grow();
    }
    info(); block(); when(); redraw();
  }

  function choose(i) { sel = i; $("pick").value = i ?? ""; info(); redraw(); }
  function stop() { clearInterval(timer); timer = null; $("play").textContent = "▶ 育つ様子"; }
  function play() {
    if (timer) return stop();
    if (t >= end) go(0);
    $("play").textContent = "■ 止める";
    timer = setInterval(() => { if (t >= end) stop(); else go(t + 1, true); }, 620);
  }
  const find = (e) => {
    const r = view.getBoundingClientRect(), p = [e.clientX - r.left, e.clientY - r.top];
    for (let k = hits.length - 1; k >= 0; k--) if (hits[k][1].some((q) => inside(p, q))) return hits[k][0];
    return null;
  };

  $("slider").addEventListener("input", (e) => { stop(); go(+e.target.value, true); });
  $("play").addEventListener("click", play);
  $("pick").addEventListener("change", (e) => choose(e.target.value === "" ? null : +e.target.value));
  $("way").addEventListener("change", (e) => { way = e.target.value; zoom = 1; panX = panY = 0; block(); redraw(); });
  $("theme").addEventListener("click", () => { const d = document.documentElement.dataset; if (d.theme === "dark") delete d.theme; else d.theme = "dark"; block(); when(); redraw(); });
  let drag = null;
  view.addEventListener("pointerdown", (e) => { drag = [e.clientX, e.clientY, panX, panY, false]; view.setPointerCapture(e.pointerId); });
  view.addEventListener("pointermove", (e) => {
    if (drag) {
      const dx = e.clientX - drag[0], dy = e.clientY - drag[1];
      if (Math.hypot(dx, dy) > 4) drag[4] = true;
      if (drag[4]) { panX = drag[2] + dx; panY = drag[3] + dy; redraw(); }
      return;
    }
    const i = find(e);
    if (i !== hover) { hover = i; view.style.cursor = i == null ? "grab" : "pointer"; info(); redraw(); }
  });
  view.addEventListener("pointerup", (e) => { const d = drag; drag = null; if (d && !d[4]) choose(find(e)); });
  view.addEventListener("pointercancel", () => { drag = null; });
  view.addEventListener("pointerleave", () => { if (hover != null) { hover = null; info(); redraw(); } });
  const zoomAt = (x, y, by) => {
    const z = clamp(zoom * by, 1, 12), r = view.getBoundingClientRect(), q = z / zoom, cx = x - r.width / 2, cy = y - r.height / 2;
    panX = z === 1 ? 0 : cx - (cx - panX) * q; panY = z === 1 ? 0 : cy - (cy - panY) * q; zoom = z;
    block(); redraw();
  };
  view.addEventListener("wheel", (e) => { e.preventDefault(); const r = view.getBoundingClientRect(); zoomAt(e.clientX - r.left, e.clientY - r.top, Math.exp(-e.deltaY * 0.0015)); }, { passive: false });
  addEventListener("keydown", (e) => {
    if (/^(SELECT|INPUT|BUTTON)$/.test(e.target.tagName) && e.key !== "Escape") return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const r = view.getBoundingClientRect(), alive = town.now.map((n, i) => (n ? i : -1)).filter((i) => i >= 0).sort((p, q) => town.now[q].code - town.now[p].code || p - q);
    const step = (d) => { hover = null; const k = alive.indexOf(sel); choose(alive[(k < 0 ? (d > 0 ? 0 : alive.length - 1) : k + d + alive.length) % alive.length]); };
    const keys = {
      ArrowLeft: () => { stop(); go(t - 1, true); }, ArrowRight: () => { stop(); go(t + 1, true); }, Home: () => { stop(); go(0, true); }, End: () => { stop(); go(end, true); },
      ArrowDown: () => step(1), ArrowUp: () => step(-1), Escape: () => { hover = null; choose(null); }, " ": play,
      "+": () => zoomAt(r.width / 2, r.height / 2, 1.3), "=": () => zoomAt(r.width / 2, r.height / 2, 1.3), "-": () => zoomAt(r.width / 2, r.height / 2, 1 / 1.3),
      0: () => { zoom = 1; panX = panY = 0; block(); redraw(); },
    };
    if (keys[e.key]) { e.preventDefault(); keys[e.key](); }
  });
  addEventListener("resize", () => { block(); when(); redraw(); });
  go(t);
}
