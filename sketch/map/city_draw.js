// 街を描く(土地・通り・建物・名前)。数え方と場所は Python(city.py)が決めてあり、ここでは、決まった大きさで写すだけ。
// 上に重ねるもの(循環・依存・交通など)は、overlay_*.js が OVERLAYS に1つずつ足す。ここは、どれがあるかを知らない。
"use strict";
const DATA = JSON.parse(document.getElementById("data").textContent);
const $ = (id) => document.getElementById(id);
const KIND = ["rust", "mac", "iphone", "test", "tool"];
const KIND_NAME = ["Rust", "Swift(macOS)", "Swift(iPhone)", "試験", "道具・設計"];
const FONT = '"Hiragino Sans","Hiragino Kaku Gothic ProN","Noto Sans JP","Yu Gothic","IPAPGothic",sans-serif';
const COS = Math.cos(Math.PI / 6);
const BIG = 1000; // これ以上の行数は「大きすぎる」として、二重の輪郭で描く
const MARGIN = 8; // 地区の境は、建物からこの広さだけ外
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

// 重ねるもの。{key, title, ready(city), ground(g), flow(g, 秒), roof(g, i, 建物), wall(g, i, 建物, 壁), above(g), names(g), legend(city), rows(g, i), panel(…)}
// どれも、無くてよい(key と title のほか)。g は drawCity が作る、描くための道具
const OVERLAYS = [];

// 街の中で、ほかと取り違えない呼び名。同じ呼び名の建物があれば、上のフォルダを添える
const nameCache = new Map();
function called(city, i) {
  if (!nameCache.has(city)) {
    const plain = city.buildings.map((b) => label(b[0], b[2])), count = new Map();
    for (const s of plain) count.set(s, (count.get(s) || 0) + 1);
    nameCache.set(city, plain.map((s, j) => {
      const up = city.buildings[j][0].split("/").slice(0, -1).filter((x) => !["src", "Sources", "crates"].includes(x)).pop();
      return count.get(s) > 1 && up && !s.includes("/") ? up + "/" + s : s;
    }));
  }
  return nameCache.get(city)[i];
}

function colors() {
  const css = getComputedStyle(document.documentElement);
  return Object.fromEntries(["paper", "land", "road", "ink", "soft", "line", "rust", "mac", "iphone", "test", "tool", "knot", "field", "grass", "flow", "glow"].map((k) => [k, css.getPropertyValue("--" + k).trim()]));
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

const b0 = (city, i) => city.buildings[i][3][0][0]; // 建った時点

/** 街を1枚描く。papers は、下の紙(土地と通り)と上の紙(建物と文字)か、1枚の紙。戻り値は、押した所を調べるための輪郭 */
function drawCity(papers, W, H, city, way, town, o) {
  const [bottom, top] = Array.isArray(papers) ? papers : [papers, papers];
  let ctx = bottom;
  const C = o.colors, plan = city.plans[way], { now, links } = town, k = o.scale;
  const S = (x, y, z = 0) => { const [u, v] = iso(x, y, z); return [u * k + o.ox, v * k + o.oy]; };
  const over = OVERLAYS.filter((v) => (o.over || []).includes(v.key) && (!v.ready || v.ready(city)));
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

  const at = (i, z = 0) => S(plan.boxes[i][0], plan.boxes[i][1], z);
  const taken = [], decks = []; // 文字の置き場所と、文字を掛けたくない所
  const g = { get ctx() { return ctx; }, W, H, S, path, text, at, C, k, city, way, town, now, links, plan, sel, mine, friends, fade, base, taken, decks, o, over, notes: [] };
  o.scene = g;

  // まだ建っていない土地は、野原。街のいちばん広いときの形を、薄く敷く
  const wild = city.buildings.map((b, i) => i).filter((i) => !now[i] && b0(city, i) > town.t);
  if (wild.length) {
    ctx.fillStyle = ctx.strokeStyle = C.field; ctx.lineWidth = 1;
    for (const l of lands(city, way, { now: city.buildings.map(() => 1) })) if (l.area > 0) { path(l.pts.map(([x, y]) => S(x, y))); ctx.fill(); ctx.stroke(); }
    ctx.strokeStyle = C.grass; ctx.lineWidth = 1; ctx.beginPath();
    for (const i of wild) { // 草。場所は番号から決める
      const [x, y, a, w, d] = plan.boxes[i], c = Math.cos(a), s = Math.sin(a);
      for (let n = 0; n < Math.min(5, 1 + (w * d) / 160); n++) {
        const u = (((i * 37 + n * 61) % 97) / 97 - 0.5) * w, v = (((i * 53 + n * 29) % 89) / 89 - 0.5) * d, [p, q] = S(x + u * c - v * s, y + u * s + v * c);
        ctx.moveTo(p - 3, q - 4); ctx.lineTo(p - 1, q); ctx.moveTo(p, q - 6); ctx.lineTo(p, q); ctx.moveTo(p + 3, q - 4); ctx.lineTo(p + 1, q);
      }
    }
    ctx.stroke();
  }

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

  for (const v of over) v.ground?.(g);

  ctx = top; // ここから上は、別の紙(あいだに、動くものの紙がはさまる)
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
    const q4 = corners(x, y, a, n.w, n.d), low = q4.map((p) => S(...p)), top = q4.map((p) => S(p[0], p[1], h));
    const faces = [0, 1, 2, 3].map((e) => [e, (e + 1) % 4]);
    const front = faces.filter(([p, q]) => (q4[q][1] - q4[p][1]) - (q4[q][0] - q4[p][0]) > 0);
    const back = faces.filter((e) => !front.includes(e));
    ctx.globalAlpha = 0.25 * f; ctx.strokeStyle = ink; ctx.lineWidth = 0.7; // 透けて見える、奥の辺
    for (const [p, q] of back) { path([low[p], low[q]], false); ctx.stroke(); }
    const rim = 2 * (n.w + n.d), cols = n.items / 2, floors = Math.round(n.h / city.floor);
    front.forEach(([p, q], side) => {
      const wall = [low[p], low[q], top[q], top[p]];
      path(wall);
      ctx.globalAlpha = 0.66 * f; ctx.fillStyle = C.land; ctx.fill();
      ctx.globalAlpha = (side ? 0.05 : 0.13) * f; ctx.fillStyle = ink; ctx.fill();
      for (const v of over) v.wall?.(g, i, n, wall, f);
      ctx.strokeStyle = ink;
      const mix = (A, B, t) => [A[0] + (B[0] - A[0]) * t, A[1] + (B[1] - A[1]) * t];
      ctx.beginPath(); ctx.lineWidth = 0.6; ctx.globalAlpha = 0.42 * f; // 階の線
      for (let r = 1; r < floors; r++) if (r % 10) { const u = mix(low[p], top[p], r / floors), v = mix(low[q], top[q], r / floors); ctx.moveTo(...u); ctx.lineTo(...v); }
      const len = Math.hypot(q4[p][0] - q4[q][0], q4[p][1] - q4[q][1]), m = Math.round((cols * len) / rim); // 柱の線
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
    for (const v of over) { v.roof?.(g, i, n, top); ctx.globalAlpha = f; }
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
    const [x, y, a] = plan.boxes[sel], n = now[sel], q = corners(x, y, a, n.w, n.d);
    ctx.strokeStyle = C.ink; ctx.lineWidth = 2; ctx.setLineDash([2, 3]);
    q.forEach((p) => { path([S(...p), S(...p, n.h)], false); ctx.stroke(); });
    path(q.map((p) => S(...p))); ctx.stroke(); ctx.setLineDash([]);
    path(q.map((p) => S(...p, n.h))); ctx.lineWidth = 3.5; ctx.stroke();
  }

  for (const v of over) v.above?.(g);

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
  const clear = (r) => !decks.some((q) => r[0] < q[2] && q[0] < r[2] && r[1] < q[3] && q[1] < r[3]);
  const put = (s, x, y, size, color, spots, weight = "", plate = false) => {
    ctx.font = `${weight} ${size}px ${FONT}`;
    const w = ctx.measureText(s).width;
    // 先に、高架などに掛からない所を探す。無ければ、掛かってもよいことにして、下に紙を敷く
    for (const [dx, dy, over = false] of [...spots, ...(decks.length ? spots.map(([p, q]) => [p, q, true]) : [])]) {
      const r = [x + dx - w / 2 - 4, y + dy - size, x + dx + w / 2 + 4, y + dy + 5];
      if (!room(r) || (plate === "open" && onRoof(r)) || (!over && !clear(r))) continue;
      taken.push(r);
      if (Math.hypot(dx, dy) > 16) { // 離して置いたら、引き出し線
        ctx.strokeStyle = C.ink; ctx.lineWidth = 0.9;
        path([[x, y], [x + dx, dy < 0 ? y + dy + 5 : y + dy - size]], false); ctx.stroke();
      }
      if (plate || over) { // 地区などの名札
        ctx.fillStyle = C.paper; ctx.fillRect(r[0], r[1], w + 8, size + 5);
        ctx.strokeStyle = C.line; ctx.lineWidth = 1; ctx.strokeRect(r[0], r[1], w + 8, size + 5);
      }
      text(s, x + dx - w / 2, y + dy, size, color, weight);
      return true;
    }
    return false;
  };
  const around = [[0, -8], [0, -24], [34, -20], [-34, -20], [0, -42], [60, -34], [-60, -34], [0, -62], [80, -56], [-80, -56], [0, -86], [100, -80], [-100, -80], [130, -50], [-130, -50], [0, -120], [130, -110], [-130, -110], [150, -10], [-150, -10], [0, -155], [170, -140], [-170, -140]];
  const roofAt = (i) => { const [x, y] = plan.boxes[i]; return S(x, y, now[i].h); };
  const score = (i) => Math.max(now[i].code / BIG, now[i].used / 20);
  let named = hits.map((x) => x[0]).filter((i) => score(i) >= 1).sort((p, q) => score(q) - score(p) || p - q).slice(0, o.names ?? 16);
  if (sel != null) {
    const strength = new Map();
    for (const [a, b, n] of mine) { const j = a === sel ? b : a; if (city.buildings[j][2] !== 3) strength.set(j, (strength.get(j) || 0) + n); }
    named = [sel, ...[...strength].sort((p, q) => q[1] - p[1] || p[0] - q[0]).slice(0, 12).map((e) => e[0]).filter((j) => j !== sel)];
  }
  for (const [s, x, y] of g.notes) put(s, x, y, 14, C.ink, [[0, 5], [0, -12], [0, 20], [26, 5], [-26, 5], [0, -34], [44, -20], [-44, -20], [0, 44]], "bold", true);
  const extra = sel == null ? over.flatMap((v) => v.names?.(g) || []).filter((i) => now[i]) : [];
  if (extra.length) named = [...new Set([...extra, ...named.slice(0, 6)])];
  for (const i of named) put(called(city, i), ...roofAt(i), i === sel ? 19 : 15, C.ink, around, "bold");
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

