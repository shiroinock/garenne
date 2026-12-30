"""街の並べ方。場所・向き・順は、どれも頼り合いと一緒に変わった強さから決める(乱数は使わない)。

長さの単位は「行の平方根」。底の広さ(単位の2乗)が、そのまま行数になる。
"""

import math
from collections import defaultdict

FLOOR = 3.0  # 頼られている数 1 つで、階が 1 つ増える。その高さ
MIN_CODE = 16  # これより短いファイルは、見えるようにこの行数として建てる
STREET = 5.0  # 通りの幅
GOLDEN = math.pi * (3 - math.sqrt(5))


def size(code, aspect):
    """底の (間口, 奥行)。掛けると行数になる"""
    area = max(code, MIN_CODE)
    return math.sqrt(area * aspect), math.sqrt(area / aspect)


def height(used):
    return FLOOR * (1 + used)


def aspect_of(uses):
    """間口と奥行の比。頼っている先が多いほど、間口が広い(1〜2)"""
    return 1 + min(uses, 30) / 30


# ---------------------------------------------------------------- 四角どうしの計算


def axes(b):
    c, s = math.cos(b[2]), math.sin(b[2])
    return (c, s), (-s, c)


def corners(b, grow=0.0):
    (ux, uy), (vx, vy) = axes(b)
    p, q = b[3] / 2 + grow, b[4] / 2 + grow
    return [(b[0] + i * p * ux + j * q * vx, b[1] + i * p * uy + j * q * vy) for i, j in ((-1, -1), (1, -1), (1, 1), (-1, 1))]


def split(a, b):
    """2つの四角 (x, y, 向き, 間口, 奥行) を分ける軸と、すき間。すき間が負なら重なっている"""
    best = (-1e9, 0.0, 0.0)
    dx, dy = b[0] - a[0], b[1] - a[1]
    A, B = axes(a), axes(b)
    for ax, ay in A + B:
        d = dx * ax + dy * ay
        ra = a[3] / 2 * abs(ax * A[0][0] + ay * A[0][1]) + a[4] / 2 * abs(ax * A[1][0] + ay * A[1][1])
        rb = b[3] / 2 * abs(ax * B[0][0] + ay * B[0][1]) + b[4] / 2 * abs(ax * B[1][0] + ay * B[1][1])
        g = abs(d) - ra - rb
        if g > best[0]:
            sign = 1 if d >= 0 else -1
            best = (g, ax * sign, ay * sign)
    return best


def reach(b):
    return math.hypot(b[3], b[4]) / 2


# ---------------------------------------------------------------- 町の材料


class Town:
    """全部の時点を合わせた、建物の敷地(いちばん大きかったときの広さ)と、引き合う強さ"""

    def __init__(self, g):
        self.names = [b["path"] for b in g["buildings"]]
        self.district = [b["district"] for b in g["buildings"]]
        at = {n: i for i, n in enumerate(self.names)}
        n = self.n = len(self.names)
        self.born, self.code, self.used, self.aspect = [None] * n, [0] * n, [0] * n, [1.0] * n
        dep = defaultdict(int)
        for t, s in enumerate(g["snaps"]):
            for p, v in s["files"].items():
                i = at[p]
                if self.born[i] is None:
                    self.born[i] = t
                self.code[i] = max(self.code[i], v[0])
                self.used[i] = max(self.used[i], v[1])
                self.aspect[i] = aspect_of(v[4])  # 最後に居たときの値で、ずっと同じ形にする
            both = defaultdict(int)
            for (a, b), c in s["links"].items():
                if a != b:
                    i, j = at[a], at[b]
                    both[(min(i, j), max(i, j))] += c
            for e, c in both.items():
                dep[e] = max(dep[e], c)
        self.lot = [size(c, a) for c, a in zip(self.code, self.aspect)]
        # 引き合う強さ = 頼り合い(出てくる回数の対数を、相手の多さで割る) + 一緒に変わった強さ
        deg = defaultdict(float)
        for (i, j), c in dep.items():
            deg[i] += math.log2(1 + c)
            deg[j] += math.log2(1 + c)
        self.pull = [dict() for _ in range(n)]
        pull = defaultdict(float)
        for (i, j), c in dep.items():
            pull[(i, j)] += 4 * math.log2(1 + c) / math.sqrt(deg[i] * deg[j]) + 0.08
        for (a, b), s in g["together"].items():
            if a in at and b in at:
                i, j = sorted((at[a], at[b]))
                pull[(i, j)] += s
        self.links = dict(sorted(pull.items()))
        for (i, j), w in self.links.items():
            self.pull[i][j] = self.pull[j][i] = w
        self.tie = [sum(p.values()) for p in self.pull]
        top = sorted(range(n), key=lambda i: (-self.used[i], self.names[i]))
        self.rank = [0] * n
        for k, i in enumerate(top):
            self.rank[i] = k
        lots = sum((w + 7) * (d + 7) for w, d in self.lot)
        self.radius = math.sqrt(lots / math.pi) * 1.15  # 街の広さの見積もり

    @staticmethod
    def near_folder(p, q):
        """同じフォルダなら、弱く引く(つながりの無いファイルの行き先を決めるため)"""
        a, b = p.split("/"), q.split("/")
        same = 0
        for x, y in zip(a, b):
            if x != y:
                break
            same += 1
        return 0.05 if a == b else 0.012 * same / max(len(a), len(b))

    def gap(self, i, j):
        """建物のあいだ。強く引き合うほど狭く、地区が違ってつながりも無ければ広い"""
        w = min(1.0, self.pull[i].get(j, 0.0))
        return 3.0 + 4.0 * (1 - w) + (6.0 if w == 0 and self.district[i] != self.district[j] else 0.0)

    def box(self, i, x, y, a):
        return (x, y, a, *self.lot[i])

    def order(self):
        """建てる順。先に生まれたものから。同じ節目の中では、もうある街に強く引かれるものから"""
        left = set(range(self.n))
        near = [0.0] * self.n
        out = []
        while left:
            i = min(left, key=lambda i: (self.born[i], -near[i], self.rank[i]))
            left.discard(i)
            out.append(i)
            for j, w in self.pull[i].items():
                near[j] += w
        return out


class Ground:
    """建った建物。近くだけを調べられるように、升目で引く"""

    CELL = 40.0

    def __init__(self, town):
        self.town, self.box, self.cells, self.widest = town, {}, defaultdict(list), max(math.hypot(*s) / 2 for s in town.lot)
        self.middle = {}  # 地区ごとの、場所の合計と軒数

    def near(self, x, y, r):
        r += self.widest + 14
        c = self.CELL
        for a in range(int((x - r) // c), int((x + r) // c) + 1):
            for b in range(int((y - r) // c), int((y + r) // c) + 1):
                yield from self.cells.get((a, b), ())

    def free(self, i, box):
        r = reach(box)
        for j in self.near(box[0], box[1], r):
            o = self.box[j]
            g = self.town.gap(i, j)
            if math.hypot(o[0] - box[0], o[1] - box[1]) < r + reach(o) + g and split(o, box)[0] < g:
                return False
        return True

    def add(self, i, box):
        self.box[i] = box
        self.cells[(int(box[0] // self.CELL), int(box[1] // self.CELL))].append(i)
        x, y, n = self.middle.get(self.town.district[i], (0.0, 0.0, 0))
        self.middle[self.town.district[i]] = (x + box[0], y + box[1], n + 1)


def _wish(town, ground, i):
    """i が居たい場所の点数を付ける関数。小さいほどよい"""
    pulls = [(*ground.box[j][:2], w) for j, w in sorted(town.pull[i].items()) if j in ground.box]
    for d, (x, y, n) in sorted(ground.middle.items()):  # 同じ(近い)フォルダは、地区ごとに、その真ん中へまとめて引く
        k = town.near_folder(town.district[i], d)
        if k:
            pulls.append((x / n, y / n, k * n))
    total = sum(w for _, _, w in pulls) or 1.0
    at = [(x, y, w / total) for x, y, w in pulls]
    # つながりが弱いものほど、外へ
    loose = 1 / (1 + 2.0 * town.tie[i])

    def cost(x, y):
        c = sum(w * math.hypot(x - a, y - b) for a, b, w in at)
        r = math.hypot(x, y)
        return c + (0.25 * r if loose < 0.5 else 1.2 * abs(r - town.radius * loose))

    return cost, at


def _heading(at, x, y):
    """引き合う相手の重心への向き"""
    dx, dy = sum(w * (a - x) for a, _, w in at), sum(w * (b - y) for _, b, w in at)
    return math.atan2(dy, dx) if math.hypot(dx, dy) > 1e-6 else 0.0


def _turn(pairs):
    """向きの平均。四角は 90 度回しても同じ並びに見えるので、4倍の角で平均する"""
    s, c = sum(w * math.sin(4 * a) for a, w in pairs), sum(w * math.cos(4 * a) for a, w in pairs)
    return math.atan2(s, c) / 4


# ---------------------------------------------------------------- 案1 引き合う力


def by_force(town):
    """引き合う組は寄り、ほかは離れる。落ち着いた所で、重なりを押しのける"""
    n = town.n
    rad = [math.hypot(*s) / 2 for s in town.lot]
    R = town.radius
    pos = [[0.0, 0.0] for _ in range(n)]
    for i in range(n):  # はじめは、頼られている順に、中心から渦に置く
        r = R * math.sqrt((town.rank[i] + 0.5) / n)
        pos[i] = [r * math.cos(GOLDEN * town.rank[i]), r * math.sin(GOLDEN * town.rank[i])]
    pairs = [(i, j, town.pull[i].get(j, 0.0) + 2 * town.near_folder(town.district[i], town.district[j])) for i in range(n) for j in range(i + 1, n)]
    rounds = 160
    for k in range(rounds):
        step = R * 0.09 * (1 - k / rounds) + 0.3
        fx, fy = [0.0] * n, [0.0] * n
        for i, j, w in pairs:
            dx, dy = pos[j][0] - pos[i][0], pos[j][1] - pos[i][1]
            d = math.hypot(dx, dy) or 0.01
            f = w * d / 12 - (rad[i] + 5) * (rad[j] + 5) * 0.42 / d
            fx[i] += f * dx / d
            fy[i] += f * dy / d
            fx[j] -= f * dx / d
            fy[j] -= f * dy / d
        for i in range(n):
            pull = 0.22 + 0.5 / (1 + town.tie[i])  # つながりの少ないものほど、街から離れすぎないように引き戻す
            gx, gy = fx[i] - pull * pos[i][0], fy[i] - pull * pos[i][1]
            m = math.hypot(gx, gy)
            s = min(step, m * 0.25) / m if m else 0
            pos[i][0] += gx * s
            pos[i][1] += gy * s
    # 向き:いちばん強く引き合う相手へ。そのあと、近所とならす
    turn = [_heading([(*pos[j], w) for j, w in town.pull[i].items()], *pos[i]) for i in range(n)]
    for _ in range(6):
        turn = [_turn([(turn[j], math.exp(-((math.dist(pos[i], pos[j]) / 45) ** 2))) for j in range(n)]) for i in range(n)]
    boxes = [list(town.box(i, *pos[i], turn[i])) for i in range(n)]
    for _ in range(1500):
        moved = False
        for i in range(n):
            a = boxes[i]
            for j in range(i + 1, n):
                b = boxes[j]
                g = town.gap(i, j)
                if abs(b[0] - a[0]) + abs(b[1] - a[1]) > 1.5 * (rad[i] + rad[j] + g):
                    continue
                s, ax, ay = split(a, b)
                if s < g - 0.01:
                    moved = True
                    push = (g - s) / 2 + 0.005
                    a[0] -= ax * push
                    a[1] -= ay * push
                    b[0] += ax * push
                    b[1] += ay * push
        if not moved:
            break
    return [tuple(b) for b in boxes], []


# ---------------------------------------------------------------- 案2 中心から同心に


def by_rings(town):
    """いちばん頼られるものを真ん中に置き、建った順に、空いている所のうち相手にいちばん近い所へ"""
    ground = Ground(town)
    for i in town.order():
        if not ground.box:
            ground.add(i, town.box(i, 0.0, 0.0, 0.0))
            continue
        cost, at = _wish(town, ground, i)
        r = reach(town.box(i, 0, 0, 0))
        spots = []
        for j in ground.box:
            o = ground.box[j]
            far = (max(o[3], o[4]) + max(town.lot[i])) / 2 + town.gap(i, j)
            for f in (1.0, 1.25):
                for k in range(24):
                    a = o[2] + k * math.pi / 12
                    x, y = o[0] + far * f * math.cos(a), o[1] + far * f * math.sin(a)
                    spots.append((round(cost(x, y), 4), round(x, 4), round(y, 4)))
        spots.sort()
        for _, x, y in spots:
            around = [(ground.box[j][2], 1.0) for j in ground.near(x, y, 0) if math.dist(ground.box[j][:2], (x, y)) < r + 30]
            box = town.box(i, x, y, _turn([(_heading(at, x, y), 1.5)] + around))
            if ground.free(i, box):
                ground.add(i, box)
                break
    return [ground.box[i] for i in range(town.n)], []


# ---------------------------------------------------------------- 案3 通りに沿って


def _road(x, y, a, length):
    return (x + math.cos(a) * length / 2, y + math.sin(a) * length / 2, a, length, STREET)


def by_streets(town):
    """建物は必ず通りに面する。相手の近くに空きが無ければ、通りを延ばすか、枝を出す"""
    ground = Ground(town)
    roads = []  # (四角, 建てた建物, つながる通り)
    order = town.order()
    first = order[0]
    w0, d0 = town.lot[first]
    roads.append((_road(-w0 / 2 - 6, 0.0, 0.0, w0 + 12), first, None))
    ground.add(first, town.box(first, 0.0, -(STREET / 2 + 1.5 + d0 / 2), 0.0))

    def road_free(r, parent):
        for j in ground.near(r[0], r[1], reach(r)):
            if split(ground.box[j], r)[0] < 1.2:
                return False
        for k, (o, _, _) in enumerate(roads):
            if k == parent:
                continue
            if math.hypot(o[0] - r[0], o[1] - r[1]) < reach(o) + reach(r) + 5 and split(o, r)[0] < 5:
                return False
        return True

    def frontage(i, r, x, y, a, side):
        w, d = town.lot[i]
        off = STREET / 2 + 1.5 + d / 2
        return town.box(i, x - math.sin(a) * off * side, y + math.cos(a) * off * side, a)

    def clear(i, box, skip=None):
        if not ground.free(i, box):
            return False
        for o, _, _ in roads:
            if math.hypot(o[0] - box[0], o[1] - box[1]) < reach(o) + reach(box) + 2 and split(o, box)[0] < 1.0:
                return False
        return True

    for i in order[1:]:
        cost, _ = _wish(town, ground, i)
        w, d = town.lot[i]
        spots = []
        for k, (r, _, _) in enumerate(roads):
            ux, uy = math.cos(r[2]), math.sin(r[2])
            half = r[3] / 2
            m = max(1, int(r[3] // 4))
            for q in range(m + 1):  # いまある通りの、空いた間口
                s = -half + r[3] * q / m
                for side in (1, -1):
                    b = frontage(i, r, r[0] + ux * s, r[1] + uy * s, r[2], side)
                    spots.append((round(cost(b[0], b[1]), 4), k, q, side, b, None))
            long = w + 8
            starts = [(half, t) for t in (0, 12, -12, 26, -26)] + [(-half, 180 + t) for t in (0, 12, -12, 26, -26)]
            for s in [half * f for f in (-0.8, -0.4, 0.0, 0.4, 0.8)]:
                starts += [(s, 90), (s, -90), (s, 75), (s, -75)]
            for q, (s, t) in enumerate(starts):  # 通りを延ばす、枝を出す
                a = r[2] + math.radians(t)
                side_way = abs(abs(t) - 90) < 20
                pad = STREET / 2 if side_way else 0.0
                x, y = r[0] + ux * s + math.cos(a) * pad, r[1] + uy * s + math.sin(a) * pad
                # 枝は、角の建物の奥行だけ先まで延ばして、その先に建てる
                for lead in (0, 14, 30) if side_way else (0,):
                    new = _road(x, y, a, long + lead)
                    mx, my = x + math.cos(a) * (lead + long / 2), y + math.sin(a) * (lead + long / 2)
                    for side in (1, -1):
                        b = frontage(i, new, mx, my, a, side)
                        extra = 5 + 0.35 * lead + (3 if side_way else 0)
                        spots.append((round(cost(b[0], b[1]) + extra, 4), k, 1000 + q * 4 + lead, side, b, new))
        spots.sort(key=lambda s: s[:4])
        for _, k, _, _, b, new in spots:
            if clear(i, b) and (new is None or (road_free(new, k) and split(new, b)[0] > 1.0)):
                if new:
                    roads.append((new, i, k))
                ground.add(i, b)
                break
        else:
            raise RuntimeError(f"置く所が無い: {town.names[i]}")
    return [ground.box[i] for i in range(town.n)], [(r, i) for r, i, _ in roads]


# ---------------------------------------------------------------- 比べるための碁盤の目


def by_grid(town):
    """フォルダを長方形の土地にし、その中に名前の順に並べる(比べるためだけの版)"""
    cell = max(max(s) for s in town.lot) * 0.42 + 5
    groups = defaultdict(list)
    for i in range(town.n):
        groups[town.district[i]].append(i)
    span = [math.ceil((max(s) + 4) / cell) for s in town.lot]  # 大きい建物は、升を縦横に2つか3つ使う
    out = [None] * town.n
    width = town.radius * 2.0
    x = y = row = 0.0
    for d in sorted(groups, key=lambda d: (-len(groups[d]), d)):
        members = sorted(groups[d], key=lambda i: town.names[i])
        slots = sum(span[i] ** 2 for i in members)
        cols = max(math.ceil(math.sqrt(slots * 1.3)), max(span[i] for i in members))
        used, spot = set(), {}
        for i in members:
            k = span[i]
            q = 0
            while True:
                c, r = q % cols, q // cols
                need = {(c + a, r + b) for a in range(k) for b in range(k)}
                if c + k <= cols and not need & used:
                    break
                q += 1
            used |= need
            spot[i] = (c + k / 2, r + k / 2)
        w, h = cols * cell, (1 + max(r for _, r in used)) * cell
        if x and x + w > width:
            x, y, row = 0.0, y + row + 14, 0.0
        for i, (c, r) in spot.items():
            out[i] = town.box(i, x + c * cell, y + r * cell, 0.0)
        x += w + 14
        row = max(row, h)
    return out, []


# ---------------------------------------------------------------- 見る向きと、描く順


def spin(boxes, roads, turn):
    """街の全体を回す。並びは変わらない"""
    xs, ys = [b[0] for b in boxes], [b[1] for b in boxes]
    cx, cy = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
    c, s = math.cos(turn), math.sin(turn)

    def go(b):
        x, y = b[0] - cx, b[1] - cy
        return (round(x * c - y * s, 3), round(x * s + y * c, 3), round(b[2] + turn, 5), b[3], b[4])

    return [go(b) for b in boxes], [(go(r), i) for r, i in roads]


def screen(x, y, z=0.0):
    """軸測図。x は右下へ、y は左下へ、z は真上へ"""
    return (x - y) * 0.8660254, (x + y) * 0.5 - z


def _inside(p, poly):
    """凸な多角形の中か(向きはどちら回りでもよい)"""
    sign = 0
    for (ax, ay), (bx, by) in zip(poly, poly[1:] + poly[:1]):
        c = (bx - ax) * (p[1] - ay) - (by - ay) * (p[0] - ax)
        if abs(c) > 1e-9:
            if sign and (c > 0) != (sign > 0):
                return False
            sign = c
    return True


def hull(points):
    pts = sorted(set(points))
    if len(pts) < 3:
        return pts

    def half(it):
        h = []
        for p in it:
            while len(h) > 1 and (h[-1][0] - h[-2][0]) * (p[1] - h[-2][1]) - (h[-1][1] - h[-2][1]) * (p[0] - h[-2][0]) <= 0:
                h.pop()
            h.append(p)
        return h[:-1]

    return half(pts) + half(pts[::-1])


def shadow(box, h):
    """画面での輪郭"""
    c = corners(box)
    return hull([screen(*p) for p in c] + [screen(*p, h) for p in c])


def in_front(a, b):
    """a が b より手前か。重ならない2つの四角を分ける軸の、見る人の側にあるほうが手前"""
    _, ax, ay = split(a, b)  # a から b への向き
    return ax + ay < 0


def hidden(boxes, heights):
    """建物ごとの、屋根の5点(角と真ん中)のうち、手前の建物に隠れる数"""
    shapes = [shadow(b, h) for b, h in zip(boxes, heights)]
    ext = [(min(p[0] for p in s), max(p[0] for p in s), min(p[1] for p in s), max(p[1] for p in s)) for s in shapes]
    out = []
    for i, b in enumerate(boxes):
        pts = [screen(*p, heights[i]) for p in corners(b) + [b[:2]]]
        gone = [False] * 5
        for j, o in enumerate(boxes):
            e = ext[j]
            hit = [k for k, p in enumerate(pts) if not gone[k] and e[0] < p[0] < e[1] and e[2] < p[1] < e[3]]
            if j != i and hit and in_front(o, b):
                for k in hit:
                    gone[k] = _inside(pts[k], shapes[j])
        out.append(sum(gone))
    return out


def best_view(boxes, roads, heights, steps=24):
    """隠れる屋根が少なく、紙に大きく入る向きへ、街ごと回す"""
    best = None
    for k in range(steps):
        turned = spin(boxes, roads, 2 * math.pi * k / steps)
        h = hidden(turned[0], heights)
        flat = [screen(*p, z) for b, t in zip(turned[0], heights) for p in corners(b) for z in (0.0, t)]
        w, d = (max(p[a] for p in flat) - min(p[a] for p in flat) for a in (0, 1))
        paper = max(w / 1.45, d) ** 2  # 紙(横 1.45:縦 1)に入れるのに要る広さ
        key = ((sum(x == 5 for x in h) * 5 + sum(h) + len(boxes) / 2) * paper, k)
        if best is None or key < best[0]:
            best = (key, turned, h)
    return best[1][0], best[1][1], best[2]


def back_to_front(boxes, heights):
    """奥から描く順。画面で重なる組だけを、手前・奥で並べる"""
    n = len(boxes)
    ext = []
    for b, h in zip(boxes, heights):
        s = shadow(b, h)
        ext.append((min(p[0] for p in s), max(p[0] for p in s), min(p[1] for p in s), max(p[1] for p in s)))
    after = [set() for _ in range(n)]
    need = [0] * n
    for i in range(n):
        for j in range(i + 1, n):
            a, b = ext[i], ext[j]
            if a[0] < b[1] and b[0] < a[1] and a[2] < b[3] and b[2] < a[3]:
                far, close = (j, i) if in_front(boxes[i], boxes[j]) else (i, j)
                after[far].add(close)
                need[close] += 1
    depth = [b[0] + b[1] for b in boxes]
    left, out = set(range(n)), []
    while left:
        ready = [i for i in left if need[i] == 0] or list(left)  # 三すくみのときは、奥のものから
        i = min(ready, key=lambda i: (depth[i], i))
        left.discard(i)
        out.append(i)
        for j in after[i]:
            need[j] -= 1
    return out


# ---------------------------------------------------------------- 良し悪しの数


def score(town, boxes, hid, last):
    """並べ方を比べる数。last は、最後の時点の {建物: 値} と {(頼る側, 頼られる側): 回数}"""
    alive, deps = last
    pts = {i: boxes[i][:2] for i in alive}
    ids = sorted(alive)
    every = [math.dist(pts[i], pts[j]) for k, i in enumerate(ids) for j in ids[k + 1 :]]
    mean = sum(every) / len(every)
    ws = [(w, math.dist(pts[i], pts[j])) for (i, j), w in town.links.items() if i in pts and j in pts]
    pulled = sum(w * d for w, d in ws) / (sum(w for w, _ in ws) or 1)
    related = total = same = 0
    for i in ids:
        if not town.pull[i]:
            continue
        for j in sorted(ids, key=lambda j: (math.dist(pts[i], pts[j]), j))[1:6]:
            total += 1
            related += j in town.pull[i]
            same += town.district[i] == town.district[j]
    cx, cy = sum(p[0] for p in pts.values()) / len(pts), sum(p[1] for p in pts.values()) / len(pts)
    out = {i: math.dist(pts[i], (cx, cy)) for i in ids}
    hubs = sorted(ids, key=lambda i: (-town.used[i], town.names[i]))[:10]
    vx = sum(boxes[b][0] - boxes[a][0] for a, b in deps)
    vy = sum(boxes[b][1] - boxes[a][1] for a, b in deps)
    way = sum(math.dist(pts[a], pts[b]) for a, b in deps) or 1
    return {
        "near": round(pulled / mean, 3),  # 引き合う組の距離 ÷ 全部の組の距離
        "kin": round(related / max(total, 1), 3),  # いちばん近い5軒のうち、つながりのある割合
        "same": round(same / max(total, 1), 3),  # 同じく、同じ地区の割合
        "hub": round(sum(out[i] for i in hubs) / len(hubs) / (sum(out.values()) / len(out)), 3),  # 頼られる10軒の、中心からの近さ
        "hidden": sum(h == 5 for h in hid),  # 屋根が全部隠れる建物
        "partly": sum(0 < h < 5 for h in hid),
        "north": round(math.degrees(math.atan2(vy, vx)), 1),  # 頼る側から頼られる側への、平均の向き
        "pull": round(math.hypot(vx, vy) / way, 3),  # その向きのそろい方(0〜1)
    }


WAYS = {
    "streets": ("通りに沿って伸びる", by_streets),
    "rings": ("頼られる中心から育つ", by_rings),
    "force": ("引き合う力で集める", by_force),
    "grid": ("碁盤の目(比べるため)", by_grid),
}


def arrange(town, way, last):
    boxes, roads = WAYS[way][1](town)
    heights = [height(u) for u in town.used]
    boxes, roads, hid = best_view(boxes, roads, heights, 4 if way == "grid" else 24)
    return {"boxes": boxes, "roads": roads, "order": back_to_front(boxes, heights), "score": score(town, boxes, hid, last)}
