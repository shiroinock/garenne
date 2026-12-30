// 街の頁(1枚の図面と、比べの版)の動き。描くのは city_draw.js、重ねるものは overlay_*.js
"use strict";
const want = new URLSearchParams(location.hash.slice(1));
if (want.get("theme") === "dark") document.documentElement.dataset.theme = "dark";
for (const v of OVERLAYS) v.want?.(want);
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
    drawCity(ctx, W, H, city, way, townAt(city, city.marks.length - 1), { ...view, colors: colors(), names: way === "grid" ? 0 : 7, plain: true, over: ["loops", "deps"], least: 7, blocked: [[0, 0, cap.offsetWidth + 4, cap.offsetHeight + 4]] });
  }
}

// ---------------------------------------------------------------- 1枚の図面

function sheet() {
  const city = DATA.cities[0], end = city.marks.length - 1, view = $("view");
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const known = (name) => { const i = city.buildings.findIndex((b) => b[0] === name || label(b[0]) === name || called(city, city.buildings.indexOf(b)) === name); return i < 0 ? null : i; };
  let way = want.get("way") in city.plans ? want.get("way") : Object.keys(city.plans)[0];
  let t = want.has("t") ? clamp(+want.get("t") || 0, 0, end) : end;
  let sel = want.has("sel") ? known(want.get("sel")) : null, hover = null;
  let zoom = Math.max(1, Math.min(12, +want.get("zoom") || 1)), panX = 0, panY = 0, hits = [], town, timer = null, rise = null, queued = false, scene = null;
  // はじめに重ねるもの:数の付いた重ねもの(交通)があればそれだけ、無ければ、循環と依存
  const stack = OVERLAYS.filter((v) => !v.ready || v.ready(city)), data = stack.filter((v) => v.ready);
  let over = want.has("over") ? want.get("over").split(",") : (data.length ? data : stack).map((v) => v.key);
  const shown = () => stack.filter((v) => over.includes(v.key));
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
  const rows = () => [
    ...city.kinds.map((k) => [roofs[k], KIND_NAME[k]]),
    [mark('<path d="M3 13 17 20 31 13M3 13 17 6 31 13" stroke="var(--ink)"/>'), "底の広さ=行数(試験を除く)"],
    [mark('<path d="M9 2V20H25V2ZM9 8H25M9 14H25" stroke="var(--ink)"/>'), "階の数=頼られている数+1"],
    [mark('<path d="M5 6V18H29V6ZM11 6V18M17 6V18M23 6V18" stroke="var(--ink)"/>'), "柱の線=関数と型(2つで1本)"],
    [tile("ink", '<path d="M17 6 26 11 17 16 8 11Z" stroke="var(--ink)"/>'), "二重の輪郭=1,000行以上"],
    ...shown().flatMap((v) => v.legend({ mark, city })),
    ...(town && city.buildings.some((b, i) => !town.now[i] && b[3][0][0] > t) ? [[mark('<path d="M1 3H33V19H1Z" fill="var(--field)"/><path d="M8 9l2 5M12 7v7M16 9l-2 5M22 9l1 4M25 7v6M28 9l-1 4" stroke="var(--grass)"/>'), "野原=まだ建っていない土地"]] : []),
  ];
  const legend = () => { $("legend").innerHTML = "<h2>凡例</h2><ul>" + rows().map(([s, w]) => `<li>${s}<span>${w}</span></li>`).join("") + "</ul>"; };
  for (const v of stack) {
    const l = document.createElement("label"), c = document.createElement("input");
    c.type = "checkbox"; c.checked = over.includes(v.key);
    c.addEventListener("change", () => { over = c.checked ? [...over, v.key] : over.filter((k) => k !== v.key); again(); });
    l.append(c, " " + v.title);
    $("over").append(l);
  }
  // 重ねるものの欄(交通の物差しや上位など)。建物の欄が出ているあいだは、引っ込める
  function panel() {
    const box = $("panel"), v = shown().find((v) => v.panel);
    box.hidden = !v || !$("info").hidden;
    if (!box.hidden) v.panel(box, city, town, again);
  }
  function again() { legend(); info(); panel(); block(); redraw(); }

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
    if (i == null || !town.now[i]) { box.hidden = true; panel(); return; }
    const n = town.now[i], b = city.buildings[i];
    const out = town.links.filter((l) => l[0] === i).sort((p, q) => q[2] - p[2]), into = town.links.filter((l) => l[1] === i);
    const tests = into.filter((l) => city.buildings[l[0]][2] === 3).length;
    const row = (k, v) => `<tr><td>${k}</td><td>${v}</td></tr>`;
    box.innerHTML = `<h2></h2><p></p><table>${row("行数", num(n.code))}${row("頼られている数", n.used + (tests ? `(ほかに試験 ${tests})` : ""))}${row("頼っている数", out.length)}${row("中の関数と型", n.items)}${row("循環", n.ring ? n.ring + " 棟の輪の中" : "外")}${shown().flatMap((v) => v.rows?.({ city, town }, i) || []).map((r) => row(...r)).join("")}</table>${out.length ? "<h3>頼っている先(名前が出てくる回数)</h3><ul></ul>" : ""}`;
    box.querySelector("h2").textContent = b[0].split("/").pop();
    box.querySelector("p").textContent = `${b[0]}・${KIND_NAME[b[2]]}`;
    for (const [, j, c] of out.slice(0, 6)) { const li = document.createElement("li"); li.textContent = `${called(city, j)}(${c})`; box.querySelector("ul").append(li); }
    if (out.length > 6) { const li = document.createElement("li"); li.textContent = `ほか ${out.length - 6}`; box.querySelector("ul").append(li); }
    box.hidden = false;
    $("panel").hidden = true;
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

  // 重ねるものの欄は、右上か、凡例の隣。街が大きく入るほうへ
  function best(W, H) {
    if (!shown().some((v) => v.panel)) return search(W, H, [0, 0, 0, 0]);
    const box = $("panel"), L = $("legend").offsetWidth - 2, w = 358;
    room = Math.max(box.offsetHeight + 14, room); // 引っ込んでいても空けておく(選ぶたびに街が動かないように)
    const right = search(W, H, [W - w, 0, W, room]), left = search(W, H, [L, 0, L + w, room]), side = left.scale > right.scale * 1.03;
    box.style.left = side ? L + "px" : "auto";
    box.style.right = side ? "auto" : "-1px";
    return side ? left : right;
  }

  // 凡例・題字欄・物差しと hole を避けて、いちばん大きく入る縮尺と場所を探す
  let room = 0;
  const fits = new Map();
  function search(W, H, hole) {
    const holes = [$("legend"), $("block")].map((b) => [b.offsetWidth + 14, b.offsetHeight + 14]);
    const key = [way, W, H, holes, hole].join();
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
          return !(x < holes[0][0] && y < holes[0][1]) && !(x > W - holes[1][0] && y > H - holes[1][1]) && !(x > hole[0] && x < hole[2] && y < hole[3]) && !(x < 104 && y > H * 0.55) && y > 26;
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
    if (zoom > 1) { ctx.fillStyle = C.paper; ctx.globalAlpha = 0.88; ctx.fillRect(12, y0 - (top + 1) * city.floor * k - 34, 104, (top + 1) * city.floor * k + 44); ctx.globalAlpha = 1; } // 寄ると、街が下に入る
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

  // 紙は3枚:土地と通り、その上を動くもの、建物と文字。動くときは、真ん中の1枚だけを描き直す
  function draw() {
    queued = false;
    const [low] = prepare($("ground")), [ctx, W, H] = prepare(view), C = colors(), v = current(), f = view.getBoundingClientRect();
    const blocked = [...document.querySelectorAll(".box")].filter((b) => !b.hidden && getComputedStyle(b).position === "absolute").map((b) => { const r = b.getBoundingClientRect(); return [r.left - f.left - 4, r.top - f.top - 4, r.right - f.left + 4, r.bottom - f.top + 4]; });
    blocked.push([0, H * 0.5, 96, H]);
    const o = { ...v, colors: C, sel: sel ?? hover, blocked, rise, over, names: W < 700 ? 5 : 16 };
    hits = drawCity([low, ctx], W, H, city, way, town, o);
    scene = o.scene;
    ruler(ctx, H, v.scale, C);
    flow();
  }
  let running = false;
  const began = performance.now(), still = () => calm.matches || want.has("shot");
  function flow() {
    const [ctx] = prepare($("flow")), moving = scene ? scene.over.filter((v) => v.flow) : [];
    if (!moving.length) return;
    const g = Object.create(scene, { ctx: { value: ctx } });
    for (const v of moving) v.flow(g, still() ? 0 : (performance.now() - began) / 1000);
    if (!still() && !running && !document.hidden) { running = true; requestAnimationFrame(() => { running = false; flow(); }); }
  }
  document.addEventListener("visibilitychange", () => { if (!document.hidden) flow(); });
  calm.addEventListener("change", flow);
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
      for (const i of list) g.append(new Option(`${called(city, i)}(${num(town.now[i].code)}行)`, i));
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
    legend(); info(); panel(); block(); when(); redraw();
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
  if (want.has("at") && known(want.get("at")) != null) { // その建物を真ん中に
    const r = view.getBoundingClientRect(), v = current(), [x, y] = iso(...city.plans[way].boxes[known(want.get("at"))].slice(0, 2));
    panX = r.width / 2 - (x * v.scale + v.ox); panY = r.height / 2 - (y * v.scale + v.oy);
    block(); redraw();
  }
}
