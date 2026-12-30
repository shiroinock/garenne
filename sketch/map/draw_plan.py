"""案A 敷地図:モジュールを建物、ファイルを部屋に見立てて、行数の面積で敷く。建物の間の依存は、通路で結ぶ。"""

from collections import defaultdict

from svg import Svg, components, fit, label, squarify, step, tip, when, width_of


def building_name(m):
    parts = m.split("/")
    if len(parts) == 1:
        return m
    if parts[-1] == "src":
        return parts[-2]
    if len(parts) > 2 and parts[-2] == "src":
        return f"{parts[-3]} の {parts[-1]}"
    return f"{parts[0]} の {parts[-1]}"


def draw(d, theme):
    s = Svg(1800, 1420, theme, "敷地図", "モジュールを建物、ファイルを部屋に見立てた、作りの見取り図")
    t = s.t
    rooms = defaultdict(list)
    for f in d["files"]:
        if f["layer"] is not None:
            rooms[f["module"]].append(f)
    mods = {m["path"]: m for m in d["modules"] if m["path"] in rooms}
    edges = [e for e in d["module_edges"] if e["from"] in mods and e["to"] in mods]
    home = {f["path"]: m for m, fs in rooms.items() for f in fs}
    inside = defaultdict(int)
    for e in d["edges"]:
        if "back" in e:
            inside[home[e["from"]]] += home[e["from"]] == home[e["to"]]

    q = d["summary"]
    s.heading(
        "敷地図 ― 大きさと、よく変わる所と、建物の間の通路",
        [
            f"{when(d)}。製品のコード {q['product_files']} ファイル・{q['product_code']:,} 行(試験を除く)。"
            "建物=モジュール、部屋=ファイル、部屋の広さ=行数。",
            "通路=建物をまたぐ依存(太いほど多い。矢印は頼る側から頼られる側へ)。柱の数字=その部屋に頼っているファイルの数(各建物の上位)。",
        ],
    )
    s.ramp_legend(40, 128)
    s.rect(652, 126, 7, 22, t["tangle"])
    s.text(670, 142, "帯=循環の中(たどると自分に戻る)", 13, t["sub"])
    s.circle(946, 137, 11, t["ink"])
    s.text(946, 142, "9", 13, t["bg"], "middle", 700)
    s.text(964, 142, "柱=頼られている数", 13, t["sub"])
    s.path("M1108,137H1150", t["accent"], 5, extra='stroke-dasharray="9 5"')
    s.arrow(1164, 137, 1, 0, 15, t["accent"])
    s.text(1174, 142, "赤い破線=逆向きの通路", 13, t["sub"])

    plots = components(sorted(mods), [(e["from"], e["to"]) for e in edges])
    plots.sort(key=lambda c: (-sum(mods[m]["code"] for m in c), c))
    size = lambda c: sum(mods[m]["code"] for m in c)
    plots = [p for p in plots if size(p) >= 300]
    place = {}
    big, rest = plots[0], plots[1:]
    top_h = 800
    _plot(big, mods, edges, (40, 170, 1720, top_h), place)
    x = 40
    # 小さい敷地も名前が読める幅を持たせる。行数どおりの広さにならない分は、注に書く
    free = 1720 - 30 * (len(rest) - 1)
    share = [max(size(p), 0.32 * sum(map(size, rest)) if len(rest) > 1 else 0) for p in rest]
    for p, v in zip(rest, share):
        w = free * v / sum(share)
        _plot(p, mods, edges, (x, 170 + top_h + 24, w, 372), place)
        x += w + 30

    for plot in [big] + rest:
        lane = 0
        for e in edges:
            if e["from"] in plot:
                lane += _corridor(s, place, e, plot, lane)
    for m, (x, y, w, h) in sorted(place.items()):
        fs = rooms[m]
        head = 48
        s.rect(x, y, w, h, t["bg"], t["wall"], 5, tip=m)
        name = building_name(m)
        s.text(x + 10, y + 20, fit(name, 16, w - 16), 16, weight=700)
        note = f"{len(fs)} 部屋・{sum(f['code'] for f in fs):,} 行・中の依存 {inside[m]} 本"
        if width_of(note, 13) > w - 16:
            note = f"{sum(f['code'] for f in fs):,} 行"
        s.text(x + 10, y + 39, note, 13, t["sub"])
        cells = squarify([(f["path"], f["code"]) for f in fs], x + 4, y + head, w - 8, h - head - 4)
        pillars = {f["path"] for f in sorted(fs, key=lambda f: (-f["used_by"], f["path"]))[:8] if f["used_by"] >= 9}
        for f in sorted(fs, key=lambda f: f["path"]):
            if f["path"] not in cells:
                continue
            cx, cy, cw, ch = cells[f["path"]]
            k = step(f["changes"]["commits"])
            s.rect(cx, cy, cw, ch, t["ramp"][k], t["wall"], 1.6, tip=tip(f))
            band = 0
            if f["cycle"] is not None and cw > 9 and ch > 9:
                band = 6
                s.rect(cx + 1, cy + 1, 6, ch - 2, t["tangle"])
            ink = t["ramp_ink"][k]
            room = cw - band - 9
            fs_ = 14 if cw * ch > 9000 else 13
            nm = label(f["path"])
            pill = f["path"] in pillars and cw > 40 and ch > 44
            if ch >= 19 and width_of(nm, fs_) <= room or (room > 40 and ch >= 19):
                s.text(cx + band + 5, cy + 16, fit(nm, fs_, room), fs_, ink, weight=600)
                info = f"{f['code']}行"
                if ch >= 38 and width_of(info, 13) <= room - (30 if pill and ch < 78 else 0):
                    s.text(cx + band + 5, cy + 33, info, 13, ink)
            if pill:
                r = 13
                s.circle(cx + cw - r - 4, cy + ch - r - 4, r, t["ink"], t["bg"], 1.5, tip=tip(f))
                s.text(cx + cw - r - 4, cy + ch - r + 1, f["used_by"], 13, t["bg"], "middle", 700)
    small = [m for m in mods if m not in place]
    note = "建物の中の広さは行数に比例する。小さい建物は、読めるように広げてある。名前の無い部屋は、重ねると(ブラウザで)名前が出る。"
    if small:
        note += f" 300 行に満たない {len(small)} つは省いた。"
    s.text(40, 1400, note, 13, t["sub"])
    return s.out()


def _plot(plot, mods, edges, box, place):
    """1つの敷地。頼る側を左、頼られる側を右の列に置く。上に、列を飛び越す通路の道を空ける"""
    x, y, w, h = box
    cols = defaultdict(list)
    for m in plot:
        cols[mods[m]["layer"]].append(m)
    order = sorted(cols, reverse=True)
    at = {m: order.index(mods[m]["layer"]) for m in plot}
    jump = sum(abs(at[e["from"]] - at[e["to"]]) > 1 for e in edges if e["from"] in plot)
    lane = 8 + 32 * jump
    y, h = y + lane, h - lane
    gap = 116
    free = w - gap * (len(order) - 1)
    want = [max(sum(mods[m]["code"] for m in cols[c]) ** 0.92, 0) for c in order]
    low = min(190 if len(order) > 2 else 250, free / len(order) * 0.9)
    total = sum(want)
    ws = [max(low, free * v / total) for v in want]
    over = sum(ws) - free
    grow = sum(v - low for v in ws)
    ws = [v - over * (v - low) / grow if grow else v for v in ws]
    dens = max(sum(mods[m]["code"] for m in cols[c]) / (cw * h) for c, cw in zip(order, ws))
    for c, cw in zip(order, ws):
        ms = sorted(cols[c], key=lambda m: (-mods[m]["code"], m))
        hs = [min(h, max(130, 52 + mods[m]["code"] / dens / cw)) for m in ms]
        room = h - 14 * (len(ms) - 1)
        if sum(hs) > room:
            hs[0] -= sum(hs) - room
        yy = y + (h - sum(hs) - 14 * (len(ms) - 1)) / 2
        for m, hh in zip(ms, hs):
            place[m] = (x, yy, cw, hh)
            yy += hh + 14
        x += cw + gap


def _corridor(s, place, e, plot, lane):
    """通路を1本描く。上の道を使ったら 1 を返す(次の通路は、別の道を通る)"""
    t = s.t
    ax, ay, aw, ah = place[e["from"]]
    bx, by, bw, bh = place[e["to"]]
    wide = min(46, 3 + e["files"] ** 0.5 * 2.5)
    text = f"{e['files']}本"
    tipx = f"{e['from']} → {e['to']}\nファイルの組 {e['files']}、名前の出てくる回数 {e['count']}"
    back = e["back"]
    color = t["accent"] if back else t["line"]
    dash = 'stroke-dasharray="9 5"' if back else ""
    step_right = bx > ax
    left, right = ((ax, ay, aw, ah), (bx, by, bw, bh)) if step_right else ((bx, by, bw, bh), (ax, ay, aw, ah))
    between = [p for m, p in place.items() if m in plot and left[0] + left[2] < p[0] and p[0] + p[2] < right[0]]
    if ax == bx:  # 同じ列の上下
        return 0
    if not between and max(left[1], right[1]) > min(left[1] + left[3], right[1] + right[3]):
        # 高さが重ならない:横に出てから、相手の下(か上)に入る
        y, x = ay + ah / 2, bx + bw / 2
        up = by < ay
        end = by + bh + 3 if up else by - 3
        s.path(f"M{ax + aw + 3 if step_right else ax - 3:.1f},{y:.1f}H{x:.1f}V{end + (15 if up else -15):.1f}", color, max(5, round(wide, 1)), tip=tipx, extra=dash)
        s.arrow(x, end, 0, -1 if up else 1, 18, color)
        s.text((left[0] + left[2] + right[0]) / 2, y - wide / 2 - 8, text, 14, t["accent"] if back else t["ink"], "middle", 700, True)
        return 0
    if not between:
        x0, x1 = left[0] + left[2] + 3, right[0] - 3
        lo, hi = max(left[1], right[1]), min(left[1] + left[3], right[1] + right[3])
        y = lo + (hi - lo) * (0.8 if back else 0.4)
        if hi < lo:
            y = right[1] + right[3] / 2
        if back:
            wide = max(5, wide)
        head = max(15, wide * 0.8)
        a, b = (x0, x1) if step_right else (x1, x0)
        sign = 1 if step_right else -1
        s.path(f"M{a:.1f},{y:.1f}H{b - sign * head:.1f}", color, round(wide, 1), tip=tipx, extra=dash)
        s.arrow(b, y, sign, 0, head * 1.1, color)
        s.text((x0 + x1) / 2, y - wide / 2 - 8, text, 14, t["accent"] if back else t["ink"], "middle", 700, True)
    else:
        # 上の道を回る。1本ごとに高さと出入り口をずらす
        level = min(p[1] for m, p in place.items() if m in plot)
        y = level - 26 - lane * 32
        a, b = ax + aw * (0.9 - 0.2 * lane), bx + bw * (0.3 + 0.2 * lane)
        if back:
            wide = max(5, wide)
        s.path(f"M{a:.1f},{ay - 3:.1f}V{y:.1f}H{b:.1f}V{by - 17:.1f}", color, round(min(wide, 22), 1), tip=tipx, extra=dash)
        s.arrow(b, by - 3, 0, 1, 18, color)
        s.text(a + (b - a) * 0.5, y + 5, text, 14, t["accent"] if back else t["ink"], "middle", 700, True)
        return 1
    return 0
