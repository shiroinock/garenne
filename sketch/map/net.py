"""道すじ。建物から建物へ、街のどこを通って行くかを決める。どの並べ方にも、同じ形で答える。

通りのある並べ方では、通りの上だけを歩く。通りの無い並べ方では、建物のすき間を歩く(広い所の真ん中を好む)。
何が通るか(呼び出しの回数など)は、ここでは知らない。乱数は使わず、同じ並びなら同じ道すじになる。
"""

import math
from collections import defaultdict
from heapq import heappop, heappush

import layout

CELL = 2.5  # すき間を歩くときの、升の大きさ


def _nearest_on(road, x, y):
    """通りの真ん中の線の上で、いちばん近い場所(端からの長さ)と、そこまでの距離"""
    cx, cy, a, length = road[:4]
    ux, uy = math.cos(a), math.sin(a)
    s = max(-length / 2, min(length / 2, (x - cx) * ux + (y - cy) * uy))
    return s, math.hypot(x - cx - ux * s, y - cy - uy * s)


def _on(road, s):
    return road[0] + math.cos(road[2]) * s, road[1] + math.sin(road[2]) * s


def _edge_point(box, x, y):
    """建物の壁の上で、(x, y) にいちばん近い点"""
    (ux, uy), (vx, vy) = layout.axes(box)
    dx, dy = x - box[0], y - box[1]
    p = max(-box[3] / 2, min(box[3] / 2, dx * ux + dy * uy))
    q = max(-box[4] / 2, min(box[4] / 2, dx * vx + dy * vy))
    return box[0] + p * ux + q * vx, box[1] + p * uy + q * vy


class Graph:
    def __init__(self):
        self.at, self.next = [], []

    def node(self, x, y):
        self.at.append((x, y))
        self.next.append([])
        return len(self.at) - 1

    def join(self, a, b, cost):
        self.next[a].append((b, cost))
        self.next[b].append((a, cost))

    def tree(self, start, goals):
        """start からの、いちばん安い道の親。goals に全部着いたらやめる"""
        best, parent, left = {start: 0.0}, {start: None}, set(goals)
        heap, done = [(0.0, start)], set()
        while heap and left:
            c, v = heappop(heap)
            if v in done:
                continue
            done.add(v)
            left.discard(v)
            for w, k in self.next[v]:
                d = c + k
                if d < best.get(w, 1e18):
                    best[w], parent[w] = d, v
                    heappush(heap, (d, w))
        return parent


def _streets(boxes, roads):
    """通りの網。枝の根もとは、先に出来た通りのうち、いちばん近いものにつなぐ"""
    g = Graph()
    stops = [{} for _ in roads]  # 通りごとの {端からの長さ: 点}

    def stop(k, s):
        s = round(s, 2)
        if s not in stops[k]:
            stops[k][s] = g.node(*_on(roads[k], s))
        return stops[k][s]

    for k, r in enumerate(roads):
        if k:
            x, y = _on(r, -r[3] / 2)
            _, s, p = min((_nearest_on(roads[p], x, y)[1], _nearest_on(roads[p], x, y)[0], p) for p in range(k))
            g.join(stop(k, -r[3] / 2), stop(p, s), 1.0)
    doors = []
    for b in boxes:
        k = min(range(len(roads)), key=lambda k: (round(layout.split(roads[k], b)[0], 2), k))
        s, _ = _nearest_on(roads[k], b[0], b[1])
        on = stop(k, s)
        x, y = g.at[on]
        d = g.node(*_edge_point(b, x, y))
        g.join(d, on, 1.0)
        doors.append(d)
    for st in stops:
        line = sorted(st.items())
        for (s, a), (t, b) in zip(line, line[1:]):
            g.join(a, b, t - s)
    return g, doors


def _gaps(boxes):
    """すき間の網。建物の中も通れることにするが、とても高くつく(どこへも行けない建物を作らないため)"""
    x0, x1 = min(b[0] - layout.reach(b) for b in boxes) - 10, max(b[0] + layout.reach(b) for b in boxes) + 10
    y0, y1 = min(b[1] - layout.reach(b) for b in boxes) - 10, max(b[1] + layout.reach(b) for b in boxes) + 10
    w, h = int((x1 - x0) / CELL) + 1, int((y1 - y0) / CELL) + 1
    far = [6.0] * (w * h)  # いちばん近い壁までの距離(6 で打ち切り)。中なら -1
    for b in boxes:
        r = layout.reach(b) + 6
        for i in range(max(0, int((b[0] - r - x0) / CELL)), min(w, int((b[0] + r - x0) / CELL) + 2)):
            for j in range(max(0, int((b[1] - r - y0) / CELL)), min(h, int((b[1] + r - y0) / CELL) + 2)):
                x, y = x0 + i * CELL, y0 + j * CELL
                p, q = _edge_point(b, x, y)
                d = math.hypot(x - p, y - q) or -1.0
                far[i * h + j] = min(far[i * h + j], d)
    price = [80.0 if d < 0.4 else 1 + 1.1 * max(0.0, 3 - d) + 0.12 * max(0.0, d - 4) for d in far]
    g = Graph()
    for i in range(w):
        for j in range(h):
            g.node(x0 + i * CELL, y0 + j * CELL)
    for i in range(w):
        for j in range(h):
            a = i * h + j
            for di, dj in ((1, 0), (0, 1), (1, 1), (1, -1)):
                if i + di < w and 0 <= j + dj < h:
                    b = a + di * h + dj
                    g.join(a, b, (price[a] + price[b]) / 2 * math.hypot(di, dj))
    doors = []
    for b in boxes:
        r = layout.reach(b) + 6
        best = (1e18, 0)
        for i in range(max(0, int((b[0] - r - x0) / CELL)), min(w, int((b[0] + r - x0) / CELL) + 2)):
            for j in range(max(0, int((b[1] - r - y0) / CELL)), min(h, int((b[1] + r - y0) / CELL) + 2)):
                a = i * h + j
                p, q = _edge_point(b, *g.at[a])
                best = min(best, (price[a] * 2 + math.hypot(g.at[a][0] - p, g.at[a][1] - q), a))
        d = g.node(*_edge_point(b, *g.at[best[1]]))
        g.join(d, best[1], 1.0)
        doors.append(d)
    return g, doors


def _thin(pts, slack):
    """まっすぐな所の点を間引く(Douglas-Peucker)"""
    if len(pts) < 3:
        return pts
    (ax, ay), (bx, by) = pts[0], pts[-1]
    long = math.hypot(bx - ax, by - ay) or 1e-9
    k, d = max(((i, abs((p[0] - ax) * (by - ay) - (p[1] - ay) * (bx - ax)) / long) for i, p in enumerate(pts[1:-1], 1)), key=lambda e: (e[1], -e[0]))
    return [pts[0], pts[-1]] if d < slack else _thin(pts[: k + 1], slack)[:-1] + _thin(pts[k:], slack)


def weave(boxes, roads, pairs):
    """pairs は [(建物, 建物)]。{lines: [[x, y, …]], routes: [[±(線の番号+1), …]]} を返す。

    線は、枝分かれから枝分かれまでの1本。routes は pairs と同じ順で、負の番号は、線を逆にたどる。
    """
    g, doors = _streets(boxes, roads) if roads else _gaps(boxes)
    want = defaultdict(set)
    for a, b in pairs:
        if a != b:
            want[min(a, b)].add(max(a, b))
    walks, used = {}, defaultdict(set)
    for a in sorted(want):
        parent = g.tree(doors[a], [doors[b] for b in want[a]])
        for b in sorted(want[a]):
            walk, v = [], doors[b]
            while v is not None:
                walk.append(v)
                v = parent[v]
            walk.reverse()
            walks[(a, b)] = walk
            for p, q in zip(walk, walk[1:]):
                used[p].add(q)
                used[q].add(p)
    ends = {v for v, n in used.items() if len(n) != 2} | {doors[i] for i in range(len(boxes)) if doors[i] in used}
    lines, number, routes = [], {}, {}
    for key in sorted(walks):
        walk, out, start = walks[key], [], 0
        for i in range(1, len(walk)):
            if walk[i] in ends:
                part = tuple(walk[start : i + 1])
                back = part[::-1]
                if part not in number and back not in number:
                    number[part] = len(lines)
                    lines.append([round(c, 1) for v in _thin([g.at[v] for v in part], 0.0 if roads else 1.3) for c in v])
                out.append(number[part] + 1 if part in number else -number[back] - 1)
                start = i
        routes[key] = out
    return {"lines": lines, "routes": [routes[(a, b)] if a < b else [-k for k in reversed(routes[(b, a)])] if a > b else [] for a, b in pairs]}
