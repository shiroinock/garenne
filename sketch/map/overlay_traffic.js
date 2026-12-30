// 重ねるもの:交通。車の数と速さと帯の濃さ=通った回数(段)。縁の線の間=1回に通ったバイト(測れた道だけ)。
// 数は overlay_traffic.py が結び付けたもの。測っていない道は点線にし、数を推し量らない。
"use strict";

// ---- 計算(画面が無くても動く。tests/test_traffic.py が確かめる)

const STEP = 4; // 1段で4倍
const TOPMOST = 12;

/** 回数の段。0 は通らなかった、1 は 1〜3 回、2 は 4〜15 回、… */
function level(v) {
  if (!(v > 0)) return 0;
  let n = 1;
  for (let edge = STEP; v >= edge && n < TOPMOST; edge *= STEP) n++;
  return n;
}
const mid = (v) => (Array.isArray(v) ? v[0] : v);

/** 種類ごとの回数を、選んだ合わせ方で1つの数にする。totals は、種類ごとの全部の道の合計 */
function blend(counts, totals, kind, mix) {
  if (kind >= 0) return mid(counts[kind]);
  if (mix !== "even") return counts.reduce((s, v) => s + mid(v), 0);
  const some = totals.filter((t) => t > 0).length || 1; // どの種類も同じ重さで。1万回のうち何回か
  return (counts.reduce((s, v, k) => s + (totals[k] ? mid(v) / totals[k] : 0), 0) / some) * 10000;
}
const totalsOf = (data) => data.kinds.map((_, k) => data.roads.reduce((s, r) => s + mid(r[3][k]), 0));

/** 道すじに沿って、線ごとに足し合わせる。only があれば、その建物につながる道だけ */
function pile(data, way, pick, only = null) {
  const net = data.nets[way], totals = totalsOf(data), n = net.lines.length;
  const out = { go: new Float64Array(n), come: new Float64Array(n), wide: new Float64Array(n), unseen: new Uint8Array(n), idle: new Uint8Array(n) };
  data.roads.forEach((r, i) => {
    if (only != null && r[0] !== only && r[1] !== only) return;
    const v = r[2] ? blend(r[3], totals, pick.kind, pick.mix) : 0;
    for (const s of net.routes[i]) {
      const e = Math.abs(s) - 1;
      if (!r[2]) out.unseen[e] = 1;
      else if (v > 0) out[s > 0 ? "go" : "come"][e] += v;
      else out.idle[e] = 1;
      if (r[5]) out.wide[e] = Math.max(out.wide[e], r[5][2]);
    }
  });
  return out;
}

/** 1回に通るバイトの、縁から縁までの広さ(街の長さの単位)。4倍で 1.6 ずつ広がる */
const kerb = (bytes) => (bytes > 0 ? 1.6 + 1.6 * Math.max(0, Math.log(bytes / 64) / Math.log(4)) : 0);

/** 混む順の道(口は別に出す) */
function busiest(data, pick, count) {
  const totals = totalsOf(data);
  return data.roads.map((r, i) => [blend(r[3], totals, pick.kind, pick.mix), i]).filter(([v, i]) => data.roads[i][2] && !data.roads[i][5] && v > 0).sort((p, q) => q[0] - p[0] || p[1] - q[1]).slice(0, count);
}

/** 名前のある関数はあるのに、1つも通っていない建物(関数の多い順) */
function closed(data, pick) {
  return Object.entries(data.buildings).filter(([, b]) => b[0] > 0 && passed(b, pick) === 0).map(([i, b]) => [+i, b[0]]).sort((p, q) => q[1] - p[1] || p[0] - q[0]);
}
const passed = (b, pick) => (pick.kind >= 0 ? b[1][pick.kind] : b[2]);

/** 幅の分かる道 [[バイト, 回数]] のうち、細いのに混む1本と、広いのに通らない1本の番号。どちらも、この中の真ん中と比べて */
function oddRoads(rows) {
  if (rows.length < 3) return { tight: null, loose: null };
  const half = (k) => rows.map((r) => r[k]).sort((p, q) => p - q)[Math.floor((rows.length - 1) / 2)], wide = half(0), many = half(1);
  const most = (test, by) => rows.map((r, i) => [r, i]).filter(([r]) => test(r)).sort((p, q) => by(q[0]) - by(p[0]) || p[1] - q[1])[0]?.[1] ?? null;
  return { tight: most(([b, n]) => b <= wide && n > many, ([b, n]) => n / b), loose: most(([b, n]) => b > wide && n <= many, ([b, n]) => b / (n + 1)) };
}

// ---- 描くこと

if (typeof OVERLAYS !== "undefined") (() => {
  const pick = { kind: -1, mix: "sum" };
  const of = (city) => city.layers?.traffic;
  const here = (g) => { const d = of(g.city); return d && d.at === g.town.t ? d : null; };
  const size = (n) => (n >= 1024 ? (n / 1024).toFixed(n < 10240 ? 1 : 0) + " KB" : num(n) + " B");
  const times = (v) => (pick.mix === "even" && pick.kind < 0 ? (v >= 10 ? num(Math.round(v)) : v.toFixed(1)) : num(v));
  const unit = () => (pick.mix === "even" && pick.kind < 0 ? "/1万回" : "回");
  const speed = (n) => 10 + 5 * n, space = (n) => Math.max(9, 118 / n ** 1.05); // 1秒に進む長さと、車の間(どちらも画面の点)
  const rank = (i) => "①②③④⑤⑥⑦⑧⑨"[i];

  // 線を画面の点にし、長さを測っておく
  const trace = (g, line) => {
    const pts = [], len = [0];
    for (let i = 0; i < line.length; i += 2) pts.push(g.S(line[i], line[i + 1]));
    for (let i = 1; i < pts.length; i++) len.push(len[i - 1] + Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]));
    return { pts, len };
  };
  const beside = (pts, d) => pts.map(([x, y], i) => { // 線を、進む向きの左へ d ずらす
    const [p, q] = [pts[Math.max(0, i - 1)], pts[Math.min(pts.length - 1, i + 1)]], l = Math.hypot(q[0] - p[0], q[1] - p[1]) || 1;
    return [x + ((q[1] - p[1]) / l) * d, y - ((q[0] - p[0]) / l) * d];
  });
  const band = (n, k) => (0.7 + 0.046 * n * n) * Math.min(k, 5);

  function streets(g, d) {
    const { ctx, C, k, path, sel } = g, net = d.nets[g.way], lines = net.lines.map((l) => trace(g, l));
    const seen = pile(d, g.way, pick), mine = sel == null ? seen : pile(d, g.way, pick, sel);
    g.traffic = { lines, sum: mine };
    const strokes = (test, style) => { ctx.beginPath(); lines.forEach(({ pts }, e) => { if (test(e)) pts.forEach((p, i) => (i ? ctx.lineTo(...p) : ctx.moveTo(...p))); }); style(); ctx.stroke(); ctx.setLineDash([]); ctx.globalAlpha = 1; };
    ctx.lineCap = "butt";
    const load = (s, e) => s.go[e] + s.come[e];
    strokes((e) => mine.unseen[e] && !load(mine, e), () => { ctx.setLineDash([1.5, 4.5]); ctx.strokeStyle = C.soft; ctx.lineWidth = 1.5; });
    strokes((e) => mine.idle[e] && !load(mine, e), () => { ctx.strokeStyle = C.line; ctx.lineWidth = 1.1; });
    if (sel != null) strokes((e) => load(seen, e) && !load(mine, e), () => { ctx.strokeStyle = C.flow; ctx.globalAlpha = 0.16; ctx.lineWidth = 2; });
    // 縁の線:1回に通ったバイトを測れた道だけ
    lines.forEach(({ pts }, e) => {
      const w = kerb(mine.wide[e]) * k;
      if (!w) return;
      path([...beside(pts, w / 2), ...beside(pts, -w / 2).reverse()]);
      ctx.fillStyle = C.land; ctx.fill();
      ctx.strokeStyle = C.ink; ctx.lineWidth = 1.8;
      for (const s of [1, -1]) { path(beside(pts, (s * w) / 2), false); ctx.stroke(); }
    });
    ctx.lineCap = "round"; // 帯:段が上がるほど太く、濃い
    for (let n = 1; n <= TOPMOST; n++) strokes((e) => level(load(mine, e)) === n, () => { ctx.strokeStyle = C.flow; ctx.globalAlpha = Math.min(1, 0.18 + 0.07 * n); ctx.lineWidth = band(n, k); });
    ctx.lineCap = "butt";
  }

  // 車。seconds が進むと動く。0 のままなら、間の詰まり方だけで見せる
  function cars(g, seconds) {
    const t = g.traffic;
    if (!t) return;
    const { ctx, C, k } = g, long = Math.max(3.5, Math.min(14, k * 2.5)), wide = Math.max(2.4, Math.min(7, k * 1.15));
    ctx.beginPath();
    t.lines.forEach(({ pts, len }, e) => {
      const all = len[len.length - 1], w = band(level(t.sum.go[e] + t.sum.come[e]), k);
      for (const [v, dir] of [[t.sum.go[e], 1], [t.sum.come[e], -1]]) {
        const n = level(v);
        if (!n || all < long) continue;
        const gap = Math.max(space(n), long * 1.35);
        for (let s = (seconds * speed(n) + gap / 2) % gap, j = 1; s < all; s += gap) {
          const at = dir > 0 ? s : all - s;
          if (dir > 0) while (j < len.length - 1 && len[j] < at) j++;
          else { j = 1; while (j < len.length - 1 && len[j] < at) j++; }
          const [px, py] = pts[j - 1], [qx, qy] = pts[j], l = len[j] - len[j - 1] || 1, ux = ((qx - px) / l) * dir, uy = ((qy - py) / l) * dir;
          const f = (at - len[j - 1]) / l, off = Math.max(w * 0.24, wide * 0.62), x = px + (qx - px) * f + uy * off, y = py + (qy - py) * f - ux * off, a = long / 2, b = wide / 2;
          ctx.moveTo(x - ux * a - uy * b, y - uy * a + ux * b); ctx.lineTo(x + ux * a - uy * b * 0.6, y + uy * a + ux * b * 0.6);
          ctx.lineTo(x + ux * a + uy * b * 0.6, y + uy * a - ux * b * 0.6); ctx.lineTo(x - ux * a + uy * b, y - uy * a - ux * b); ctx.closePath();
        }
      }
    });
    ctx.fillStyle = C.glow; ctx.fill(); ctx.strokeStyle = C.ink; ctx.lineWidth = 0.8; ctx.stroke();
  }

  // 道すじの真ん中の点(番号の札を置く所)
  const middleOf = (g, i) => {
    const net = here(g).nets[g.way], run = net.routes[i], at = g.traffic.lines, sum = run.reduce((s, e) => s + at[Math.abs(e) - 1].len.at(-1), 0);
    let left = sum / 2;
    for (const s of run) {
      const { pts, len } = at[Math.abs(s) - 1], all = len.at(-1);
      if (left > all) { left -= all; continue; }
      const p = s > 0 ? left : all - left, j = Math.max(1, len.findIndex((l) => l >= p)), f = (p - len[j - 1]) / (len[j] - len[j - 1] || 1);
      return [pts[j - 1][0] + (pts[j][0] - pts[j - 1][0]) * f, pts[j - 1][1] + (pts[j][1] - pts[j - 1][1]) * f];
    }
    return null;
  };

  const shut = (g, i) => { const b = here(g)?.buildings[i]; return b && b[0] > 0 && passed(b, pick) === 0; };

  OVERLAYS.push({
    key: "traffic",
    title: "交通",
    moves: true,
    ready: (city) => !!of(city),
    ground(g) { g.traffic = null; const d = here(g); if (d) streets(g, d); },
    flow: cars,
    wall(g, i, n, wall, f) { // 下から、試験が通った関数の割合だけ、窓に明かりがつく
      const b = here(g)?.buildings[i];
      if (!b || !b[0]) return;
      const { ctx, C } = g, r = Math.min(1, passed(b, pick) / b[0]), mix = (A, B) => [A[0] + (B[0] - A[0]) * r, A[1] + (B[1] - A[1]) * r];
      if (r) { g.path([wall[0], wall[1], mix(wall[1], wall[2]), mix(wall[0], wall[3])]); ctx.globalAlpha = 0.34 * f; ctx.fillStyle = C.glow; ctx.fill(); }
      else { g.path(wall); ctx.globalAlpha = 0.5 * f; ctx.fillStyle = C.ink; ctx.fill(); }
    },
    roof(g, i, n, top) {
      if (!shut(g, i)) return;
      const { ctx, C } = g;
      ctx.strokeStyle = C.ink; ctx.lineWidth = 1.8;
      g.path([top[0], top[2]], false); ctx.stroke(); g.path([top[1], top[3]], false); ctx.stroke();
    },
    above(g) {
      const d = here(g);
      if (!d) return;
      // 建物の陰になった太い流れも、薄く透かして見せる
      const { ctx, C, k } = g, { lines, sum } = g.traffic;
      ctx.strokeStyle = C.flow; ctx.globalAlpha = 0.28;
      for (let n = 5; n <= TOPMOST; n++) {
        ctx.beginPath();
        lines.forEach(({ pts }, e) => { if (level(sum.go[e] + sum.come[e]) === n) pts.forEach((p, i) => (i ? ctx.lineTo(...p) : ctx.moveTo(...p))); });
        ctx.lineWidth = band(n, k); ctx.stroke();
      }
      ctx.globalAlpha = 1;
      if (g.o.plain) return;
      if (g.sel == null) {
        busiest(d, pick, 5).forEach(([, i], n) => { const p = middleOf(g, i); if (p) g.notes.push([rank(n), ...p]); });
        for (const [i] of closed(d, pick)) if (g.now[i]) g.notes.push(["休", ...g.at(i, g.now[i].h)]);
      }
    },
    names(g) { const d = here(g); return d ? [...new Set(busiest(d, pick, 5).flatMap(([, i]) => d.roads[i].slice(0, 2)))] : []; },
    legend: ({ mark }) => [
      [mark('<path d="M1 6H33" stroke="var(--flow)" stroke-width="2" opacity=".35"/><path d="M1 15H33" stroke="var(--flow)" stroke-width="7"/><path d="M3 15H8M12 15H17M21 15H26" stroke="var(--glow)" stroke-width="3"/>'), "帯と車=通った回数。混むほど太く濃く、車が詰まり、速い"],
      [mark('<path d="M1 4H33M1 18H33" stroke="var(--ink)" stroke-width="1.8"/><path d="M1 11H33" stroke="var(--flow)" stroke-width="3"/>'), "両わきの実線=1回に通るバイトの幅(測れた道だけ)"],
      [mark('<path d="M1 11H33" stroke="var(--line)" stroke-width="1.2"/>'), "細い線=測ったが、1回も通らなかった"],
      [mark('<path d="M1 11H33" stroke="var(--soft)" stroke-width="1.6" stroke-dasharray="1.5 4.5"/>'), "点線=測っていない"],
      [mark('<path d="M9 2V20H25V2Z" stroke="var(--ink)"/><path d="M10 9H24V19H10Z" fill="var(--glow)"/>'), "窓の明かり=試験が通った関数の割合"],
      [mark('<path d="M17 3 31 11 17 19 3 11Z" stroke="var(--ink)"/><path d="M17 3V19M3 11H31" stroke="var(--ink)" stroke-width="1.8"/>'), "「休」とバツ=試験が1度も通っていない"],
    ],
    rows(g, i) { // 選んだ建物の欄に足す行
      const d = of(g.city), b = d?.buildings[i];
      if (!d) return [];
      if (d.at !== g.town.t) return [["交通", "この時点は測っていない"]];
      if (!b) return [["交通", "測っていない"]];
      const totals = totalsOf(d), sum = (side) => d.roads.reduce((s, r) => s + (r[side] === i && !r[5] ? blend(r[3], totals, pick.kind, pick.mix) : 0), 0);
      const own = (list) => (pick.kind >= 0 ? mid(list[pick.kind]) : list.reduce((s, v) => s + mid(v), 0));
      return [["ほかの建物から呼ばれた", times(sum(1)) + unit()], ["ほかの建物を呼んだ", times(sum(0)) + unit()], ["試験から直接呼ばれた", num(own(b[4])) + "回"], ["中どうしの呼び出し", num(own(b[3])) + "回"], ["試験が通った関数", `${passed(b, pick)} / ${b[0]}`],
        ...b[5].slice(0, 2).map(([f, n, mean]) => ["記録 " + f, `${num(n)}回・平均 ${size(mean)}`])];
    },
    panel(box, city, town, change) {
      const d = of(city), name = (i) => called(city, i), brief = (i) => label(city.buildings[i][0], city.buildings[i][2]), el = (tag, text, cls) => { const e = document.createElement(tag); if (text != null) e.textContent = text; if (cls) e.className = cls; return e; };
      box.replaceChildren(el("h2", "交通"));
      if (d.at !== town.t) {
        box.append(el("p", `この時点の交通は測っていない。測ったのは ${city.marks[d.at][1]}(${d.commit})だけ。`));
        return;
      }
      box.append(el("p", "試験を流したときの交通。本物の使い方の交通ではない。", "warn"));
      const choose = (title, list, value, set) => { const l = el("label", title + " "), s = el("select"); for (const [v, t] of list) s.append(new Option(t, v)); s.value = value; s.addEventListener("change", () => { set(s.value); change(); }); l.append(s); return l; };
      const line = el("div", null, "choices");
      line.append(choose("試験", [[-1, "全部"], ...d.kinds.map((k, i) => [i, `${k[1]}(${k[2]}本)`])], pick.kind, (v) => { pick.kind = +v; }));
      if (pick.kind < 0) line.append(choose("合わせ方", [["sum", "回数を足す"], ["even", "種類ごとに同じ重さ"]], pick.mix, (v) => { pick.mix = v; }));
      box.append(line);
      const scale = el("div", null, "scale"); // 物差し:段ごとの、帯と車
      scale.innerHTML = `<svg width="318" height="46" viewBox="0 0 318 46" role="img" aria-label="回数の物差し。1段で4倍">` + [1, 3, 5, 7, 9, 11].map((n, j) => {
        const x = j * 53 + 2, from = STEP ** (n - 1), text = from >= 1e4 ? num(Math.round(from / 1e4)) + "万" : num(from);
        let c = "";
        for (let s = 5; s < 46; s += Math.max(9.5, space(n))) c += `M${x + s} 14h5`;
        return `<path d="M${x} 14h48" stroke="var(--flow)" stroke-width="${band(n, 2)}" opacity="${Math.min(1, 0.18 + 0.07 * n)}"/><path d="${c}" stroke="var(--glow)" stroke-width="2.6"/><text x="${x + 24}" y="41" text-anchor="middle" font-size="13" fill="var(--ink)">${text}〜</text>`;
      }).join("") + "</svg>";
      box.append(scale, el("p", `${unit() === "回" ? "回数" : "1万回のうちの回数"}。1段で4倍、ここには1段おきに出す`));
      const table = (title, rows) => { box.append(el("h3", title)); const t = el("table"); for (const r of rows) { const tr = el("tr"); r.forEach((c) => tr.append(el("td", c))); t.append(tr); } box.append(t); };
      table("いちばん混む道(幅は、どれも測れていない)", busiest(d, pick, 5).map(([v, i], n) => [`${rank(n)} ${name(d.roads[i][0])} → ${name(d.roads[i][1])}`, times(v) + unit()]));
      const totals = totalsOf(d), mouths = d.roads.filter((r) => r[5]).map((r) => [r, blend(r[3], totals, pick.kind, pick.mix)]).sort((p, q) => p[0][5][2] - q[0][5][2] || q[1] - p[1]);
      const odd = oddRoads(mouths.map(([r, v]) => [r[5][2], v]));
      if (mouths.length) table("幅の分かる道(細い順。1回の平均バイト)", mouths.map((m, j) => [`${j === odd.tight ? "◆ " : j === odd.loose ? "◇ " : ""}${m[0][5][0] === "core" ? "本体の口" : "持ち手の口"} ${brief(m[0][0])}→${brief(m[0][1])}`, size(m[0][5][2]), m[1] > 0 ? times(m[1]) + unit() : "通らない"]));
      if (odd.tight != null || odd.loose != null) box.append(el("p", "◆ 細いのに混む ◇ 広いのに空く(この表の中で比べて)"));
      const idle = closed(d, pick);
      table(`試験が通っていない建物 ${idle.length} 棟`, idle.length ? idle.slice(0, 5).map(([i, n]) => [name(i), `関数 ${n}`]).concat(idle.length > 5 ? [[`ほか ${idle.length - 5} 棟`, ""]] : []) : [["無い", ""]]);
      const dim = Object.entries(d.buildings).map(([i, b]) => [+i, b[0] - passed(b, pick), b[0]]).filter(([, n, all]) => n > 0 && n < all).sort((p, q) => q[1] - p[1] || p[0] - q[0]);
      if (dim.length && idle.length < 4) table("通っていない関数の多い建物(一部は通っている)", dim.slice(0, 3).map(([i, n, all]) => [name(i), `${all} のうち ${n}`]));
    },
    want(q) { if (q.has("kind")) pick.kind = +q.get("kind"); if (q.has("mix")) pick.mix = q.get("mix"); },
  });
})();

if (typeof module !== "undefined") module.exports = { oddRoads, level, blend, pile, kerb, busiest, closed, totalsOf };
