"""案C 群島:同じコミットでよく一緒に変わるファイルを、1つの島に集める。フォルダは見ない。"""

import math
from collections import defaultdict

from svg import Svg, labels, tip, when, width_of

JOIN = 0.2  # 島をくっつける、組の強さの平均
KINDS = {"crates": "R", "app": "M", "ios": "P"}


def clusters(pairs, join=JOIN):
    """組の強さの平均(無い組は 0)がいちばん高い2つから、順にくっつける"""
    s = defaultdict(float)
    members = {}
    for p in pairs:
        a, b = sorted((p["a"], p["b"]))
        s[(a, b)] = p["strength"]
        members[a], members[b] = [a], [b]
    link = {k: v for k, v in s.items()}
    while link:
        (a, b), total = max(link.items(), key=lambda kv: (kv[1] / (len(members[kv[0][0]]) * len(members[kv[0][1]])), kv[0]))
        if total / (len(members[a]) * len(members[b])) < join:
            break
        members[a] = sorted(members[a] + members.pop(b))
        merged = defaultdict(float)
        for (x, y), v in link.items():
            x, y = (a if x == b else x), (a if y == b else y)
            if x != y:
                merged[tuple(sorted((x, y)))] += v
        link = dict(merged)
    return sorted((m for m in members.values() if len(m) > 1), key=lambda m: (-len(m), m))


def _kind(f):
    if f["role"] == "test":
        return "T"
    return KINDS.get(f["path"].split("/")[0], "S")


def _settle(files, roads, call):
    """島の中の置き場。乱数を使わず、円に並べてから、引き合いと押し合いで落ち着かせる"""
    n = len(files)
    r = {f["path"]: 13 + 3.6 * f["changes"]["commits"] ** 0.5 for f in files}
    half = {f["path"]: max(r[f["path"]], width_of(call[f["path"]], 13) / 2) + 7 for f in files}
    at = {}
    ring = 24 * n**0.8 + 30
    for i, f in enumerate(sorted(files, key=lambda f: f["path"])):
        a = 2 * math.pi * i / n
        at[f["path"]] = [math.cos(a) * ring * 1.35, math.sin(a) * ring]
    keys = sorted(at)
    for turn in range(700):
        cool = 0.14 * (1 - turn / 700)
        for p in roads:
            a, b = at[p["a"]], at[p["b"]]
            for i in (0, 1):
                m = (b[i] - a[i]) * cool * p["strength"]
                a[i] += m
                b[i] -= m
        for p in roads:  # 道が、関わりのない円の上を通らないように、円をよける
            (ax, ay), (bx, by) = at[p["a"]], at[p["b"]]
            size2 = (bx - ax) ** 2 + (by - ay) ** 2 or 1
            for k in keys:
                if k in (p["a"], p["b"]):
                    continue
                u = ((at[k][0] - ax) * (bx - ax) + (at[k][1] - ay) * (by - ay)) / size2
                if 0.08 < u < 0.92:
                    ox, oy = at[k][0] - ax - u * (bx - ax), at[k][1] - ay - u * (by - ay)
                    far = (ox * ox + oy * oy) ** 0.5
                    if far < r[k] + 9:
                        nx, ny = (ox / far, oy / far) if far > 0.5 else (-(by - ay) / size2**0.5, (bx - ax) / size2**0.5)
                        m = (r[k] + 9 - far) * 0.3
                        at[k][0] += nx * m
                        at[k][1] += ny * m
        for k in keys:
            at[k][0] *= 1 - cool * 0.05
            at[k][1] *= 1 - cool * 0.09
        for i, a in enumerate(keys):
            for b in keys[i + 1 :]:
                dx, dy = at[b][0] - at[a][0], at[b][1] - at[a][1]
                ox = half[a] + half[b] + 12 - abs(dx)
                oy = r[a] + r[b] + 34 - abs(dy)
                if ox > 0 and oy > 0:
                    if ox < oy * 1.3:
                        m = ox / 2 * (1 if dx >= 0 else -1)
                        at[a][0] -= m
                        at[b][0] += m
                    else:
                        m = oy / 2 * (1 if dy >= 0 else -1)
                        at[a][1] -= m
                        at[b][1] += m
    x0 = min(at[k][0] - half[k] for k in keys) - 14
    x1 = max(at[k][0] + half[k] for k in keys) + 14
    y0 = min(at[k][1] - r[k] for k in keys) - 14
    y1 = max(at[k][1] + r[k] for k in keys) + 32
    return {k: (at[k][0] - x0, at[k][1] - y0) for k in keys}, r, x1 - x0, y1 - y0


def draw(d, theme):
    files = {f["path"]: f for f in d["files"]}
    call = labels(files)
    pairs = [p for p in d["pairs"] if p["together"] >= 3]
    lands = clusters(pairs)
    shown = []
    for m in lands:
        inside = set(m)
        roads = [p for p in pairs if p["a"] in inside and p["b"] in inside]
        heat = sum(p["together"] for p in roads)
        shown.append((heat, m, roads))
    shown.sort(key=lambda x: (-x[0], x[1]))
    cut = shown[14:]
    shown = shown[:14]
    # 棚に並べる
    placed, x, y, tall, W = [], 40, 196, 0, 1800
    blocks = [(m, roads, *_settle([files[p] for p in m], roads, call)) for _, m, roads in shown]
    blocks.sort(key=lambda b: (-b[5], b[0]))
    todo = list(blocks)
    while todo:
        hit = next((b for b in todo if x + max(b[4], 190) <= W - 40), None)
        if hit is None:
            y += tall + 58
            x, tall = 40, 0
            hit = todo[0]
        todo.remove(hit)
        placed.append((hit, x, y))
        x += max(hit[4], 190) + 26
        tall = max(tall, hit[5])
    h = y + tall + 64
    s = Svg(W, round(h), theme, "群島", "一緒に変わるファイルを同じ島に集めた図")
    t = s.t
    win = d["window"]
    s.heading(
        "群島 ― いつも一緒に変わるもの",
        [
            f"{when(d)}までの {win['commits']} コミット(マージを除く)。同じ島=同じコミットでよく一緒に変わる。フォルダの分け方は見ていない。",
            "円の大きさ=変わった回数。道の太さ=一緒に変わった割合。赤い破線は、コードに依存が見えないのに一緒に変わる、製品のコードの組。",
        ],
    )
    lx = 40
    for k, name in (("R", "Rust"), ("M", "macOS"), ("P", "iPhone"), ("T", "試験"), ("S", "道具・ほか")):
        s.circle(lx + 11, 141, 11, *_look(t, k), 2)
        s.text(lx + 11, 146, k, 13, _ink(t, k), "middle", 700)
        s.text(lx + 28, 146, name, 13, t["sub"])
        lx += 46 + width_of(name, 13)
    lx += 10
    for col, dash, name in ((t["wall"], "", "コードに依存がある"), (t["accent"], "7 5", "依存が見えない(製品どうし)"), (t["sub"], "2 4", "試験や道具との組")):
        s.path(f"M{lx},141h40", col, 4, extra=f'stroke-dasharray="{dash}"' if dash else "")
        s.text(lx + 48, 146, name, 13, t["sub"])
        lx += 72 + width_of(name, 13)
    for i, ((m, roads, at, r, w, hh), x, y) in enumerate(placed, 1):
        s.rect(x, y, w, hh, t["ground"], t["line"], 1.5, 26)
        tops = {q.split("/")[0] for q in m}
        s.text(x + 4, y - 9, f"島{i}", 15, weight=700)
        note = f"{len(m)} ファイル" + ("・土地をまたぐ" if len(tops & set(KINDS)) > 1 else "")
        s.text(x + 44, y - 9, note, 13, t["sub"])
        for p in sorted(roads, key=lambda p: (p["strength"], p["a"], p["b"])):
            (ax, ay), (bx, by) = at[p["a"]], at[p["b"]]
            prod = files[p["a"]]["role"] == files[p["b"]]["role"] == "product" and "S" not in (_kind(files[p["a"]]), _kind(files[p["b"]]))
            col, dash = (t["wall"], "") if p["linked"] else ((t["accent"], "7 5") if prod else (t["sub"], "2 4"))
            s.path(
                f"M{x + ax:.1f},{y + ay:.1f}L{x + bx:.1f},{y + by:.1f}", col, round(1 + p["strength"] * 7, 1),
                tip=f"{p['a']}\n{p['b']}\n一緒に {p['together']} 回 / どちらかが {p['either']} 回",
                extra=(f'stroke-dasharray="{dash}"' if dash else 'opacity="0.55"'),
            )  # fmt: skip
        for q in m:
            f, (cx, cy) = files[q], at[q]
            k = _kind(f)
            s.circle(x + cx, y + cy, r[q], *_look(t, k), 2, tip(f))
            s.text(x + cx, y + cy + 5, f["changes"]["commits"], 13, _ink(t, k), "middle", 700)
        for q in m:
            cx, cy = at[q]
            s.text(x + cx, y + cy + r[q] + 15, call[q], 13, anchor="middle", weight=600, halo=True)
    inside = {q for (m, *_), _, _ in placed for q in m}
    quiet = sum(1 for f in d["files"] if not f["changes"]["commits"])
    s.text(
        40, h - 24,
        f"円の中の数字=変わった回数。島に入らなかったもの:変わらなかった {quiet} ファイル、"
        f"変わったが決まった相手のいない {len(files) - quiet - len(inside)} ファイル"
        + (f"(小さい島 {len(cut)} つの分を含む)" if cut else "") + "。3回以上一緒に変わった組だけを見た。",
        13, t["sub"],
    )  # fmt: skip
    return s.out()


def _look(t, k):
    """(塗り, 縁)。種類は文字でも出すので、色は助け"""
    return {
        "R": (t["ramp"][4], t["bg"]), "M": (t["ramp"][2], t["bg"]), "P": (t["bg"], t["ramp"][4]),
        "T": (t["bg"], t["sub"]), "S": (t["block"], t["wall"]),
    }[k]  # fmt: skip


def _ink(t, k):
    return {"R": t["ramp_ink"][4], "M": t["ramp_ink"][2]}.get(k, t["ink"])
