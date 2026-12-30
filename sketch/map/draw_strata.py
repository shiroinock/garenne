"""案B 地層:頼られているものほど下に積む。下から上へ登る依存(逆向き)を、断層として赤い弧で描く。"""

from collections import defaultdict

from svg import Svg, components, fit, label, labels, tip, when, width_of

ROW, BAR = 27, 23


def land_name(files):
    top = {f["path"].split("/")[0] for f in files}
    return {"crates": "Rust の本体", "app": "macOS アプリ", "ios": "iPhone アプリ"}.get("".join(sorted(top)), "・".join(sorted(top)))


def draw(d, theme):
    t_files = {f["path"]: f for f in d["files"] if f["layer"] is not None}
    edges = [e for e in d["edges"] if "back" in e]
    lands = components(sorted(t_files), [(e["from"], e["to"]) for e in edges])
    lands = [c for c in lands if len(c) > 3] or lands
    lands.sort(key=lambda c: (-len(c), c))
    deep = max(t_files[p]["layer"] for c in lands for p in c) + 1
    top = 216
    call = labels(t_files)
    h = top + deep * ROW + 60
    s = Svg(1800, h, theme, "地層", "頼られている順に下から積んだ、作りの断面図")
    t = s.t
    s.hatch("loop", t["tangle"], 8, 1.5)
    q = d["summary"]
    s.heading(
        "地層 ― 積み重なりと、下から上へ戻る依存",
        [
            f"{when(d)}。どの段も、自分より下の段だけに頼る(赤い弧は、その例外)。いちばん下は、何にも頼らないファイル。箱の幅=行数。",
            f"赤い弧=逆向きの依存(下の段が、上の段に頼っている)。全部で {q['back_edges']} 本。"
            "太い弧は、名前の出てくる回数の多いもの(番号は右の表)。",
        ],
    )
    s.rect(40, 128, 34, 18, "url(#loop)", t["tangle"], 1.4)
    s.text(82, 142, f"斜線=循環の中({q['files_in_cycles']} ファイル)", 13, t["sub"])
    s.rect(290, 128, 34, 18, t["block"], t["wall"], 1)
    s.text(332, 142, f"無地=循環の外({q['product_files'] - q['files_in_cycles']} ファイル)", 13, t["sub"])

    table_x = 1400
    span = table_x - 40 - 34 - 56 * len(lands)
    rows = []
    need = []
    for c in lands:
        by = defaultdict(list)
        for p in c:
            by[t_files[p]["layer"]].append(p)
        rows.append(by)
        need.append(max(sum(max(t_files[p]["code"], 40) for p in ps) for ps in by.values()))
    # 幅の尺度は、土地ごとに変えない
    pads = max(len(ps) for by in rows for ps in by.values()) * 3
    ws = [max(n, sum(need) * 0.12) for n in need]
    scale = (span - pads * len(lands)) / sum(ws)
    x0 = 74
    base = top + deep * ROW
    s.path(f"M{x0 - 6},{base + 2}H{table_x - 30}", t["wall"], 3)
    for lv in range(deep):
        y = base - (lv + 1) * ROW
        if lv % 2 == 0:
            s.rect(x0 - 6, y, table_x - 30 - x0 + 6, ROW, t["ground"])
        if lv % 5 == 0:
            s.text(x0 - 14, y + 18, lv, 13, t["sub"], "end")
    s.text(40, top - 8, "段", 13, t["sub"])
    names, arcs, table = [], [], []
    picked = {}
    # 目立たせる弧:土地ごとに、回数の多い順
    for c, quota in zip(lands, [8, 6] + [2] * len(lands)):
        inside = set(c)
        back = [e for e in edges if e["back"] and e["from"] in inside]
        back.sort(key=lambda e: (-e["count"], e["from"], e["to"]))
        for e in back[:quota]:
            picked[(e["from"], e["to"])] = len(picked) + 1
    cut = next(iter(d["cuts"]), None)
    if cut and (cut["from"], cut["to"]) not in picked:
        picked[(cut["from"], cut["to"])] = "✂"
    ends = {p for e in picked for p in e}
    for c, by, w in zip(lands, rows, ws):
        width = w * scale + pads
        files = [t_files[p] for p in c]
        s.text(x0, top - 30, land_name(files), 17, weight=700)
        s.text(x0, top - 10, f"{len(c)} ファイル・{1 + max(by)} 段", 13, t["sub"])
        at = {}
        for lv in sorted(by):
            y = base - (lv + 1) * ROW + (ROW - BAR) / 2
            # 頼られている数の多いものを左に。太い弧の付くものは、弧がほかの箱に重ならないように右の端に
            line = sorted(by[lv], key=lambda p: (p in ends, -t_files[p]["used_by"], p))
            x = x0
            for p in line:
                f = t_files[p]
                bw = max(f["code"], 40) * scale
                at[p] = (x, y, bw)
                loop = f["cycle"] is not None
                s.rect(x, y, bw, BAR, t["bg"] if loop else t["block"], "none")
                s.rect(x, y, bw, BAR, "url(#loop)" if loop else "none", t["tangle"] if loop else t["wall"], 1.2, 2, tip(f))
                x += bw + 3
            for i, p in enumerate(line):
                bx, by_, bw = at[p]
                nm = label(p)
                last = i == len(line) - 1
                room = bw - 8
                if width_of(nm, 13) <= room:
                    names.append((bx + 5, by_ + 16, nm))
                elif last and bx + bw + 6 + width_of(nm, 13) < x0 + width + 40:
                    names.append((bx + bw + 5, by_ + 16, nm))
                    at[p] = (bx, by_, bw + 8 + width_of(nm, 13))  # 弧は、名前の右から出す
                elif room > 60:
                    names.append((bx + 5, by_ + 16, fit(nm, 13, room)))
        for e in edges:
            if not e["back"] or e["from"] not in at or e["to"] not in at:
                continue
            ax, ay, aw = at[e["from"]]
            bx, by_, bw = at[e["to"]]
            n = picked.get((e["from"], e["to"]))
            x1, y1 = ax + aw, ay + BAR / 2
            x2, y2 = bx + bw, by_ + BAR / 2
            far = max(x1, x2) + 24 + (y1 - y2) * (0.34 if n else 0.26)
            far = min(far, x0 + width + 44)
            arcs.append((n, x1, y1, x2, y2, far, e))
        x0 += width + 56
    arcs.sort(key=lambda a: (a[0] is not None, str(a[0])))
    for n, x1, y1, x2, y2, far, e in arcs:
        if n is None:
            s.path(f"M{x1:.1f},{y1:.1f}C{far:.1f},{y1:.1f} {far:.1f},{y2:.1f} {x2:.1f},{y2:.1f}", t["accent"], 1, extra='opacity="0.28"')
    for x, y, nm in names:
        s.text(x, y, nm, 13, weight=600, halo=True)
    used = [(x + k * 12, y - 5) for x, y, nm in names for k in range(int(width_of(nm, 13) // 12) + 1)]
    bold = []
    for n, x1, y1, x2, y2, far, e in arcs:
        if n is None:
            continue
        s.path(
            f"M{x1:.1f},{y1:.1f}C{far:.1f},{y1:.1f} {far:.1f},{y2:.1f} {x2 + 10:.1f},{y2:.1f}", t["accent"],
            3 if n != "✂" else 4, tip=f"{e['from']} → {e['to']}\n{e['count']} 回:{'、'.join(e['top'])}",
            extra='stroke-dasharray="3 5"' if n == "✂" else "",
        )  # fmt: skip
        s.arrow(x2 + 1, y2, -1, 0, 13, t["accent"])
        bold.append((n, x1, y1, x2, y2, far))
        table.append((n, e))
    for n, x1, y1, x2, y2, far in bold:
        # 番号は、弧の上で、名前やほかの番号から離れた所に置く
        spots = []
        for k in range(4, 17):
            u = k / 20
            a, b, c, g = (1 - u) ** 3, 3 * u * (1 - u) ** 2, 3 * u * u * (1 - u), u**3
            spots.append((a * x1 + (b + c) * far + g * x2, (a + b) * y1 + (c + g) * y2, abs(u - 0.5)))
        gap = lambda p: min((((p[0] - u) ** 2 + (p[1] - v) ** 2) ** 0.5 for u, v in used), default=99)
        good = [p for p in spots if gap(p) >= 27]
        mx, my, _ = min(good, key=lambda p: p[2]) if good else max(spots, key=gap)
        used.append((mx, my))
        s.circle(mx, my, 12, t["accent"], t["bg"], 2)
        s.text(mx, my + 5, n, 13, "#ffffff" if theme == "light" else "#191919", "middle", 700)
    y = top - 30
    s.text(table_x, y, "太い弧(頼る側 → 頼られる側)", 16, weight=700)
    y += 26
    table.sort(key=lambda r: (isinstance(r[0], str), str(r[0]).zfill(3)))
    for n, e in table:
        s.circle(table_x + 11, y - 5, 11, t["accent"])
        s.text(table_x + 11, y, n, 13, "#ffffff" if theme == "light" else "#191919", "middle", 700)
        s.text(table_x + 30, y, fit(f"{call[e['from']]} → {call[e['to']]}", 14, 360), 14, weight=600)
        s.text(table_x + 30, y + 18, fit(f"{e['count']} 回:{'、'.join(e['top'][:3])}", 13, 330), 13, t["sub"])
        y += 43
    if cut:
        y += 8
        s.rect(table_x - 8, y - 16, 372, 112, "none", t["accent"], 2, 6)
        s.text(table_x + 6, y + 8, "✂ 1本だけ外すなら", 16, weight=700)
        s.text(table_x + 6, y + 32, f"{call[cut['from']]} → {call[cut['to']]}({cut['count']} 回)", 14, weight=600)
        left = "・".join(str(n) for n in cut["left"][:3]) or "0"
        s.text(table_x + 6, y + 56, f"{cut['size']} ファイルの循環が、{left} に分かれる。", 14)
        s.text(table_x + 6, y + 79, "(計算の上で外したもの。直す手間は見ていない)", 13, t["sub"])
    s.text(40, h - 20, "逆向きは、循環の中で「戻る回数」がなるべく少なくなる並べ方を探して決めた(いちばん少ないとは限らない)。箱の幅は 40 行より小さくしない。", 13, t["sub"])
    return s.out()
