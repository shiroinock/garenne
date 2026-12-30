#!/usr/bin/env python3
"""『街並み』の切り口。git の記録から街を作り、1つで開ける HTML を書く。同じコミットと同じ引数なら、同じ街になる。

    python3 sketch/map/city.py --rev HEAD -o city.html
    python3 sketch/map/city.py --repo ../よそ --steps 1 --ways streets -o other.html
    python3 sketch/map/city.py --panels ways city.html -o ways.html          # 並べ方の比べ(写すための版)
    python3 sketch/map/city.py --panels cities a.html b.html -o cities.html  # 街どうしの比べ(同じ縮尺)
"""

import argparse
import json
import os
import re
from collections import Counter
from concurrent.futures import ProcessPoolExecutor

import layout
import overlay_traffic
from city_data import gather

HERE = os.path.dirname(os.path.abspath(__file__))
MARK = re.compile(r'<script type="application/json" id="data">(.*?)</script>', re.S)
# 重ねるもの。{名前: 街に重ねるデータを作る関数(無ければ None)}。描くほうは overlay_<名前>.js で、足すのはこの1行とその1ファイル
OVERLAYS = {"loops": None, "deps": None, "traffic": overlay_traffic.data}
KINDS = ("rust", "mac", "iphone", "test", "tool")


def _runs(values):
    """[(時点, 値)] を、値が変わった所だけにする"""
    out = []
    for t, v in enumerate(values):
        if (not out and v is not None) or (out and out[-1][1] != v):
            out.append([t, v])
    return out


def _title(district):
    """地区の呼び名。よくある入れ物の名前(src・Sources・crates)は省く"""
    parts = [p for p in district.split("/") if p not in ("src", "Sources", "crates", "Tests", "Kit")]
    return "/".join(parts[-2:]) if parts else ("根" if district == "." else district)


def city(g, ways, jobs=4):
    town = layout.Town(g)
    at = {n: i for i, n in enumerate(town.names)}
    snaps = g["snaps"]
    end = snaps[-1]
    last = ({at[p] for p in end["files"]}, {(at[a], at[b]): n for (a, b), n in end["links"].items()})
    if jobs > 1 and len(ways) > 1:
        with ProcessPoolExecutor(min(jobs, len(ways))) as pool:
            plans = list(pool.map(layout.arrange, *zip(*[(town, w, last) for w in ways])))
    else:
        plans = [layout.arrange(town, w, last) for w in ways]

    districts = sorted(set(town.district))
    buildings = []
    for i, b in enumerate(g["buildings"]):
        states = []
        for t, v in _runs([s["files"].get(b["path"]) for s in snaps]):
            if v is None:
                states.append([t])
            else:
                code, used, items, ring, uses = v
                w, d = layout.size(code, town.aspect[i])
                states.append([t, code, used, items, ring, uses, round(w, 2), round(d, 2), round(layout.height(used), 2)])
        buildings.append([b["path"], districts.index(b["district"]), KINDS.index(b["kind"]), states])
    links = []
    for a, b in sorted(set().union(*(s["links"] for s in snaps))):
        if a != b:
            links.append([at[a], at[b], _runs([s["links"].get((a, b)) for s in snaps])])
    town = {
        "name": g["name"],
        "floor": layout.FLOOR,
        "commits": g["commits"],
        "marksTotal": g["marks_total"],
        "marks": [[m["sha"][:7], m["date"][:16].replace("T", " "), m["subject"], m["files"], m["code"], m["links"], m["ring"]] for m in g["marks"]],
        "kinds": sorted({b[2] for b in buildings}),
        "districts": [[_title(d), d] for d in districts],
        "buildings": buildings,
        "links": links,
        "plans": {
            w: {
                "title": layout.WAYS[w][0],
                "boxes": [[round(v, 2) if k != 2 else round(v, 4) for k, v in enumerate(b)] for b in p["boxes"]],
                "roads": [[*(round(v, 3) for v in r[:4]), r[4], i] for r, i in p["roads"]],
                "order": p["order"],
                "score": p["score"],
            }
            for w, p in zip(ways, plans)
        },
    }
    layers = {k: make(town) for k, make in OVERLAYS.items() if make}
    town["layers"] = {k: v for k, v in layers.items() if v}
    return town


def page(data, title):
    with open(os.path.join(HERE, "city_page.html"), encoding="utf-8") as f:
        text = f.read()
    script = ""
    for name in ("city_draw", *("overlay_" + k for k in OVERLAYS), "city_sheet"):
        with open(os.path.join(HERE, name + ".js"), encoding="utf-8") as f:
            script += f.read()
    # 閉じタグに見える字を、JSON の中に残さない(よそのファイル名やコミットの題も入るため)
    body = json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    parts = {"TITLE": title.replace("&", "&amp;").replace("<", "&lt;"), "SCRIPT": script, "DATA": body}
    return re.sub(r"@@(TITLE|SCRIPT|DATA)@@", lambda m: parts[m.group(1)], text)


def load(path):
    with open(path, encoding="utf-8") as f:
        return json.loads(MARK.search(f.read()).group(1))["cities"][0]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("html", nargs="*", help="--panels のときに読む、この道具で書いた HTML")
    ap.add_argument("--repo", default=".")
    ap.add_argument("--rev", default="HEAD")
    ap.add_argument("--name", help="題字に書く名前(無ければ、フォルダの名前)")
    ap.add_argument("--steps", type=int, default=56, help="時間のつまみの点の数")
    ap.add_argument("--ways", default="streets,rings,force,grid", help="並べ方。" + "・".join(layout.WAYS))
    ap.add_argument("--panels", choices=("ways", "cities"))
    ap.add_argument("-o", "--out", required=True)
    a = ap.parse_args()
    if a.panels:
        data = {"cities": [load(p) for p in a.html], "panels": a.panels}
        name = "並べ方の案の比べ" if a.panels == "ways" else "街どうしの比べ"
    else:
        ways = a.ways.split(",")
        if set(ways) - set(layout.WAYS):
            ap.error("知らない並べ方: " + a.ways)
        g = gather(a.repo, a.rev, a.steps, a.name or os.path.basename(os.path.abspath(a.repo)))
        data = {"cities": [city(g, ways)]}
        kinds = Counter(b["kind"] for b in g["buildings"])
        name = f"{g['name']} の街並み"
        print(f"{g['name']}: 建物 {len(g['buildings'])}(" + "・".join(f"{k} {n}" for k, n in sorted(kinds.items())) + ")")
        for w, p in data["cities"][0]["plans"].items():
            print(" ", w, p["score"])
    with open(a.out, "w", encoding="utf-8") as f:
        f.write(page(data, name))


if __name__ == "__main__":
    main()
