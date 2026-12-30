"""重ねるもの:交通。測った数(traffic/*.json)を街の建物に結び付け、どの並べ方でも同じように通れる道すじを付ける。

    測っていない道は、測っていないと書く。数は足しも引きもせず、推し量りもしない。
"""

import json
import os

import net

HERE = os.path.dirname(os.path.abspath(__file__))
UNSEEN, SEEN = 0, 1  # 測っていない・測った


def middle(runs):
    """回ごとの数を [真ん中, 最小, 最大] に。どの回も同じなら、数1つ"""
    s = sorted(runs)
    return s[0] if s[0] == s[-1] else [s[len(s) // 2], s[0], s[-1]]


def _by_kind(values):
    return [middle(v) if isinstance(v, list) else 0 for v in values]


def _mouths(flows, kinds):
    """口(ソケット)の道。[(書く側, 読む側, 口, 向き, 種類ごとの[回数], 1回の平均, 最大)]

    頼みは、書いた側(つなぐ側)で数える。答えは、受け取った側(つなぐ側)で数える(待つ側で数えると、試験が自分でつないだ
    分まで混ざるため)。待つ側は、いちばん多く受けた製品のファイル1つ。
    """
    out = []
    for mouth in ("core", "holder"):
        rows = [f for f in flows if f[4] == mouth and not f[1]]
        size = lambda f: sum(r[1] for v in f[5] if v for r in v)
        waiters = sorted((f for f in rows if f[3] == 1 and f[2] == 0), key=lambda f: (-size(f), f[0]))
        if not waiters:
            continue
        for f in sorted((f for f in rows if f[3] == 2), key=lambda f: (f[0], -f[2])):
            count = [[r[0] for r in v] if v else 0 for v in f[5]]
            n = sum(r[0] for v in f[5] if v for r in v)
            pair = (f[0], waiters[0][0]) if f[2] else (waiters[0][0], f[0])
            out.append((*pair, mouth, "頼み" if f[2] else "答え", count, round(size(f) / n), max(r[3] for v in f[5] if v for r in v)))
    return out


def _stores(flows):
    """記録のファイル。{書いた建物: [[ファイル, 書いた回数, 1回の平均, 最大]]}(試験の全部の回の、1回あたりの平均)"""
    out = {}
    for f in flows:
        if f[3] == 0 and f[2] == 1 and not f[1] and f[4].endswith(".jsonl"):
            rows = [r for v in f[5] if v for r in v]
            n = sum(r[0] for r in rows)
            out.setdefault(f[0], []).append([f[4], round(n / max(len(v) for v in f[5] if v)), round(sum(r[1] for r in rows) / n), max(r[3] for r in rows)])
    return {p: sorted(v, key=lambda r: (-r[1], r[0])) for p, v in out.items()}


def attach(town, m):
    """town は city.city() の戻り値、m は測った数。街に重ねるデータを返す(時点が合わなければ None)"""
    at = next((i for i, x in enumerate(town["marks"]) if m["commit"].startswith(x[0])), None)
    if at is None:
        return None
    who = {b[0]: i for i, b in enumerate(town["buildings"])}
    # (呼ぶ側, 呼ばれる側) → 道
    roads = {}
    for a, test, b, counts, names in m["roads"]:
        if not test and a in who and b in who:
            roads[(who[a], who[b])] = [who[a], who[b], SEEN, _by_kind(counts), names]
    # 字面では頼っているのに、通った数の無い組。Rust は測ったうえで 0、ほかは測っていない
    measured = {who[f[0]] for f in m["files"] if f[0] in who}
    zero = [0] * len(m["kinds"])
    for a, b, runs in town["links"]:
        alive = [r for r in runs if r[0] <= at][-1:]
        if (a, b) not in roads and alive and alive[0][1] is not None and town["buildings"][a][2] < 3 and town["buildings"][b][2] < 3:
            roads[(a, b)] = [a, b, SEEN if a in measured and b in measured else UNSEEN, zero, []]
    rows = [roads[k] for k in sorted(roads)]
    for a, b, mouth, way, counts, mean, most in _mouths(m["flows"], m["kinds"]):
        if a in who and b in who:
            rows.append([who[a], who[b], SEEN, _by_kind(counts), [], [mouth, way, mean, most]])
    direct = {}
    for a, test, b, counts, _ in m["roads"]:
        if test and b in who:
            d = direct.setdefault(who[b], [0] * len(zero))
            for k, v in enumerate(_by_kind(counts)):
                d[k] += v[0] if isinstance(v, list) else v
    stores = _stores(m["flows"])
    pairs = [r[:2] for r in rows]
    return {
        "at": at,
        "commit": m["commit"][:7],
        "runs": m["runs"],
        "kinds": [[k["key"], k["title"], k["tests"]] for k in m["kinds"]],
        # [呼ぶ側, 呼ばれる側, 測ったか, 種類ごとの回数, よく呼ばれた名前, (口の道なら)[口, 向き, 1回の平均, 最大]]
        "roads": rows,
        # 建物:[名前のある関数, 種類ごとの通った関数, どれかで通った関数, 種類ごとの中の呼び出し, 試験から直接, 書いた記録]
        "buildings": {str(who[p]): [n, seen, some, _by_kind(inner), direct.get(who[p], zero), stores.get(p, [])] for p, n, seen, some, inner, _ in m["files"] if p in who},
        "nets": {w: net.weave(p["boxes"], [r[:5] for r in p["roads"]], pairs) for w, p in town["plans"].items()},
    }


def data(town, path=None):
    path = path or os.path.join(HERE, "traffic", town["name"] + ".json")
    if not os.path.exists(path):
        return None
    with open(path, encoding="utf-8") as f:
        return attach(town, json.load(f))
