// 重ねるもの:循環。輪の中の建物の屋根に赤い斜線、互いに頼り合う組に赤い二重線
"use strict";

const pairsOf = (links) => new Set(links.map(([a, b]) => a + ">" + b));

OVERLAYS.push({
  key: "loops",
  title: "循環",
  ground(g) {
    const { ctx, C, links, city, path, at } = g, both = pairsOf(links);
    for (const [a, b] of links) if (a < b && both.has(b + ">" + a) && city.buildings[a][2] < 3 && city.buildings[b][2] < 3) {
      path([at(a), at(b)], false);
      ctx.globalAlpha = 0.55 * g.base; ctx.strokeStyle = C.knot; ctx.lineWidth = 3; ctx.stroke();
      ctx.globalAlpha = 1; ctx.strokeStyle = C.land; ctx.lineWidth = 1.2; ctx.stroke();
    }
    ctx.globalAlpha = 1;
  },
  roof(g, i, n, top) { // 10 より大きい循環は、詰めて引く
    if (!n.ring) return;
    const { ctx, C } = g;
    g.path(top); ctx.save(); ctx.clip();
    ctx.strokeStyle = C.knot; ctx.lineWidth = n.ring >= 10 ? 1.1 : 0.8;
    const xs = top.map((p) => p[0]), ys = top.map((p) => p[1]), x0 = Math.min(...xs), x1 = Math.max(...xs), y0 = Math.min(...ys), y1 = Math.max(...ys);
    ctx.beginPath();
    const gap = n.ring >= 10 ? 4 : 8;
    for (let c = Math.ceil((x0 + y0) / gap) * gap; c < x1 + y1; c += gap) { ctx.moveTo(c - y0, y0); ctx.lineTo(c - y1, y1); }
    ctx.stroke(); ctx.restore();
  },
  legend: ({ mark }) => [
    [mark('<defs><clipPath id="roof"><path d="M17 3 31 11 17 19 3 11Z"/></clipPath></defs><path d="' + [8, 12, 16, 20, 24, 28, 32, 36, 40, 44].map((c) => `M${c} -4 ${c - 26} 22`).join("") + '" stroke="var(--knot)" stroke-width="1.1" clip-path="url(#roof)"/><path d="M17 3 31 11 17 19 3 11Z" stroke="var(--ink)"/>'), "赤い斜線=循環の中(粗い=9棟まで)"],
    [mark('<path d="M2 11H32" stroke="var(--knot)" stroke-width="4"/><path d="M2 11H32" stroke="var(--land)" stroke-width="1.6"/>'), "赤い二重線=互いに頼り合う組"],
  ],
});
