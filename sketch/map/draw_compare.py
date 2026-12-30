"""前後の比べ:同じ間取りに前と今を並べ、互いに頼り合う組(⇄)が、増えたか減ったかを見る。"""

from collections import defaultdict

from draw_plan import building_name
from svg import Svg, components, fit, label, labels, squarify, when, width_of


def mutual(d):
    e = {(x["from"], x["to"]) for x in d["edges"] if "back" in x}
    return {(a, b) for a, b in e if a < b and (b, a) in e}


def scores(a, b):
    """(名前, 前, 今, 良し悪し, 注)。良し悪しは 1 良くなった・-1 絡まった・0 どちらとも言えない"""
    p, q = a["summary"], b["summary"]
    big = lambda d: max(f["code"] for f in d["files"] if f["layer"] is not None)
    per = lambda s: round(s["edges"] / s["product_files"], 1)
    share = lambda s, k: round(100 * s[k] / s["product_files"])

    def less(x, y):
        return (y < x) - (y > x)

    return [
        ("製品のコード(行)", f"{p['product_code']:,}", f"{q['product_code']:,}", 0),
        ("製品のファイル", p["product_files"], q["product_files"], 0),
        ("1ファイルが頼る数(平均)", per(p), per(q), less(per(p), per(q))),
        ("いちばん大きいファイル(行)", f"{big(a):,}", f"{big(b):,}", less(big(a), big(b))),
        ("互いに頼り合う組 ⇄", p["mutual_pairs"], q["mutual_pairs"], less(p["mutual_pairs"], q["mutual_pairs"])),
        ("いちばん大きい循環(ファイル)", p["largest_cycle"], q["largest_cycle"], less(p["largest_cycle"], q["largest_cycle"])),
        ("循環の中の割合(%)", share(p, "files_in_cycles"), share(q, "files_in_cycles"), less(share(p, "files_in_cycles"), share(q, "files_in_cycles"))),
        ("逆向きの依存(本)", p["back_edges"], q["back_edges"], less(p["back_edges"], q["back_edges"])),
    ]  # fmt: skip


def draw(before, now, theme):
    s = Svg(1800, 1240, theme, "前後の比べ", "同じ間取りに前と今を並べ、頼り合いの増減を見る図")
    t = s.t
    A = {f["path"]: f for f in before["files"] if f["layer"] is not None}
    B = {f["path"]: f for f in now["files"] if f["layer"] is not None}
    ma, mb = mutual(before), mutual(now)
    call = labels(A.keys() | B.keys())
    s.heading(
        "前と今 ― 頼り合い(⇄)は、解けたか、増えたか",
        [
            f"前 {when(before)} → 今 {when(now)}。部屋の場所は前と今で同じにしてある(広さは、前と今の大きいほうの行数)。",
            "線は、互いに頼り合うファイルの組。",
        ],
    )
    lx = 300
    for col, sw, dash, name in ((t["line"], 1.6, "", "前も今もある"), (t["tangle"], 4, "", "新しく絡まった(今の側)"), (t["good"], 4, "8 5", "解けた(前の側)")):
        s.path(f"M{lx},102h40", col, sw, extra=f'stroke-dasharray="{dash}"' if dash else "")
        s.text(lx + 48, 107, name, 13, t["sub"])
        lx += 76 + width_of(name, 13)
    s.rect(lx, 93, 30, 18, t["soft"], t["tangle"], 2.5)
    s.text(lx + 38, 107, "新しい部屋", 13, t["sub"])

    # 前と今で同じ間取り
    size = {p: max(A.get(p, {"code": 0})["code"], B.get(p, {"code": 0})["code"]) for p in A.keys() | B.keys()}
    mods = defaultdict(list)
    for p in sorted(size):
        mods[(B.get(p) or A[p])["module"]].append(p)
    mods = {m: ps for m, ps in mods.items() if sum(size[p] for p in ps) >= 300}
    links = [(e["from"], e["to"]) for d in (before, now) for e in d["module_edges"] if e["from"] in mods and e["to"] in mods]
    lands = components(sorted(mods), links)
    total = lambda ms: sum(size[p] for m in ms for p in mods[m])
    PW, PH, TOP = 850, 640, 160
    outer = squarify([(i, max(total(c), 0.09 * sum(size.values()))) for i, c in enumerate(lands)], 0, 0, PW, PH)
    room, walls = {}, {}
    for i, c in enumerate(lands):
        x, y, w, h = outer[i]
        inner = squarify([(m, max(total([m]), 0.05 * total(c))) for m in c], x, y, w - 8, h - 8)
        for m, (mx, my, mw, mh) in inner.items():
            walls[m] = (mx, my, mw - 6, mh - 6)
            room.update(squarify([(p, max(size[p], 12)) for p in mods[m]], mx + 3, my + 25, mw - 12, mh - 34))
    for side, (d, have, ox) in enumerate(((before, A, 40), (now, B, 910))):
        s.text(ox, TOP - 12, ("前 " if side == 0 else "今 ") + d["commit"]["sha"][:7], 18, weight=700)
        n = len(ma) if side == 0 else len(mb)
        s.text(ox + 130, TOP - 12, f"頼り合い {n} 組・いちばん大きい循環 {d['summary']['largest_cycle']} ファイル", 14, t["sub"])
        for m, (x, y, w, h) in sorted(walls.items()):
            s.rect(ox + x, TOP + y, w, h, t["bg"], t["wall"], 3, tip=m)
            s.text(ox + x + 7, TOP + y + 18, fit(building_name(m), 14, w - 12), 14, weight=700)
            for p in mods[m]:
                rx, ry, rw, rh = room[p]
                f = have.get(p)
                if not f:
                    s.rect(ox + rx, TOP + ry, rw, rh, "none", t["line"], 1, extra='stroke-dasharray="2 4"', tip=f"{p}(まだ無い)" if side == 0 else f"{p}(もう無い)")
                    continue
                new = side == 1 and p not in A
                s.rect(ox + rx, TOP + ry, rw, rh, t["soft"] if new else t["ground"], t["line"], 1, tip=f"{p}\n{f['code']} 行")
                if new:
                    s.rect(ox + rx + 1.5, TOP + ry + 1.5, rw - 3, rh - 3, "none", t["tangle"], 2.5)
        mid = {p: (ox + r[0] + r[2] / 2, TOP + r[1] + r[3] / 2) for p, r in room.items()}
        pairs, other = (ma, mb) if side == 0 else (mb, ma)
        fresh = pairs - other
        for strong in (False, True):
            for a, b in sorted(pairs):
                if ((a, b) in fresh) != strong or a not in mid or b not in mid:
                    continue
                (x1, y1), (x2, y2) = mid[a], mid[b]
                bend = 0.14
                cx, cy = (x1 + x2) / 2 - (y2 - y1) * bend, (y1 + y2) / 2 + (x2 - x1) * bend
                col = t["line"] if not strong else (t["good"] if side == 0 else t["tangle"])
                s.path(
                    f"M{x1:.1f},{y1:.1f}Q{cx:.1f},{cy:.1f} {x2:.1f},{y2:.1f}", col, 3.2 if strong else 1.6,
                    tip=f"{a}\n⇄ {b}", extra='stroke-dasharray="8 5"' if strong and side == 0 else "",
                )  # fmt: skip
                if strong:
                    for x, y in ((x1, y1), (x2, y2)):
                        s.circle(x, y, 4, col, t["bg"], 1)
        # 名前は、新しい頼り合いの端と、大きい部屋だけ
        ends = {p for e in fresh for p in e}
        taken = []
        for p in sorted(room, key=lambda p: (p not in ends, -size[p], p)):
            nm = label(p)
            w = width_of(nm, 13)
            fresh_room = side == 1 and p not in A and p in room and w + 6 < room[p][2]
            if p not in have or (p not in ends and size[p] < 780 and not fresh_room):
                continue
            x, y = mid[p]
            wx, wy, ww, wh = walls[have[p]["module"]]
            x = min(max(x, ox + wx + w / 2 + 6), ox + wx + ww - w / 2 - 6)
            for dy in (18, -8, 32, -22, -36):
                spot = (x - w / 2, y + dy - 12, x + w / 2, y + dy + 3)
                if spot[3] > TOP + wy + wh - 4:
                    continue
                if not any(spot[0] < u[2] and u[0] < spot[2] and spot[1] < u[3] and u[1] < spot[3] for u in taken):
                    taken.append(spot)
                    s.text(x, y + dy, nm, 13, anchor="middle", weight=600, halo=True)
                    break

    y = TOP + PH + 44
    s.text(40, y, "数で見ると", 18, weight=700)
    s.text(420, y, "前", 14, t["sub"], "end")
    s.text(520, y, "今", 14, t["sub"], "end")
    s.text(590, y, "差", 14, t["sub"], "end")
    marks = {1: ("○ 良くなった", t["good"]), -1: ("× 絡まった", t["tangle"]), 0: ("― 大きさ", t["sub"])}
    rows = scores(before, now)
    for i, (name, p, q, v) in enumerate(rows):
        yy = y + 32 + i * 33
        s.path(f"M40,{yy + 10}H715", t["line"], 1)
        s.text(40, yy, name, 15)
        s.text(420, yy, p, 15, anchor="end")
        s.text(520, yy, q, 15, anchor="end", weight=700)
        x, z = (float(str(n).replace(",", "")) for n in (p, q))
        diff = f"{q - p:+}" if name.endswith("(%)") else (f"{100 * (z - x) / x:+.0f}%" if x else "")
        s.text(590, yy, diff, 14, t["sub"], "end")
        text, col = marks[v]
        if v == 0 and i > 1:
            text = "― 変わらない"
        elif v == -1 and "大きいファイル" in name:
            text = "× 大きくなった"
        s.circle(608, yy - 5, 5, col)
        s.text(620, yy, text, 14)

    def listing(x, w, title, items, empty, cols):
        s.text(x, y, title, 18, weight=700)
        if not items:
            s.text(x, y + 32, empty, 15, t["sub"])
        cap = 11 * cols
        for i, (a, b) in enumerate(items[:cap]):
            cx, yy = x + (i // 11) * (w / cols), y + 32 + (i % 11) * 25
            s.text(cx, yy, fit(f"{call[a]} ⇄ {call[b]}", 14, w / cols - 12), 14)
        if len(items) > cap:
            s.text(x, y + 32 + 11 * 25, f"ほか {len(items) - cap} 組", 13, t["sub"])

    new_rooms = B.keys() - A.keys()
    newly = sorted(mb - ma, key=lambda e: (not (e[0] in new_rooms or e[1] in new_rooms), e))
    by_new = sum(a in new_rooms or b in new_rooms for a, b in newly)
    listing(770, 590, f"新しく絡まった組 {len(newly)}(うち新しい部屋がらみ {by_new})", newly, "無い", 2)
    gone = sorted(ma - mb)
    listing(1400, 360, f"解けた組 {len(gone)}", gone, "この間に解けた組は無い。", 1)
    ca = {p for p in A if p in B and A[p]["cycle"] is not None and B[p]["cycle"] is None}
    outside = sorted(p for p in new_rooms if B[p]["cycle"] is None)
    yy = y + (32 + 25 * min(len(gone), 11) + 30 if gone else 76)
    s.text(1400, yy, f"循環の外に作れた新しい部屋 {len(outside)} / {len(new_rooms)}", 16, weight=700)
    for i, p in enumerate(outside[: max(0, int((y + 300 - yy) // 24))]):
        s.text(1400, yy + 28 + i * 24, label(p), 14)
    if ca:
        s.text(1400, y + 320, f"循環から抜けたファイル {len(ca)}", 14)
    s.text(40, 1216, "名前が変わったファイルは、消えたものと新しいものとして数える。頼り合いは、ファイルどうしが直接に互いを使っている組。", 13, t["sub"])
    return s.out()
