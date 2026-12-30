"""向きのある図の計算:循環、逆向きの辺、層。どれも、同じ入力なら同じ結果になる(乱数を使わず、順を名前でそろえる)。"""

from collections import defaultdict


def cycles(nodes, edges):
    """強連結成分のうち、2つ以上のもの(大きい順)。互いに行き来できるファイルのかたまり"""
    adj = defaultdict(list)
    for a, b in sorted(edges):
        adj[a].append(b)
    index, low, on, stack, out = {}, {}, set(), [], []
    for start in sorted(nodes):
        if start in index:
            continue
        work = [(start, iter(adj[start]))]
        index[start] = low[start] = len(index)
        stack.append(start)
        on.add(start)
        while work:
            v, it = work[-1]
            for w in it:
                if w not in index:
                    index[w] = low[w] = len(index)
                    stack.append(w)
                    on.add(w)
                    work.append((w, iter(adj[w])))
                    break
                if w in on:
                    low[v] = min(low[v], index[w])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[v])
                if low[v] == index[v]:
                    comp = []
                    while True:
                        w = stack.pop()
                        on.discard(w)
                        comp.append(w)
                        if w == v:
                            break
                    if len(comp) > 1:
                        out.append(sorted(comp))
    return sorted(out, key=lambda c: (-len(c), c))


def _order(comp, edges):
    """循環の中の並べ方。逆向きになる辺の重さの合計が、なるべく小さくなる順(頼る側が先)を探す。

    最小であることは約束しない(厳密に解くと時間がかかる)。貪欲に並べてから、1つずつ動かして良くなる限り直す。
    """
    w = defaultdict(int)
    for (a, b), n in edges.items():
        w[(a, b)] = n
    left, right, rest = [], [], set(comp)
    outs = {v: {b: n for (a, b), n in edges.items() if a == v} for v in comp}
    ins = {v: {a: n for (a, b), n in edges.items() if b == v} for v in comp}

    def bal(v, table):
        return sum(n for u, n in table[v].items() if u in rest)

    while rest:
        sink = next((v for v in sorted(rest) if bal(v, outs) == 0), None)
        if sink is not None:
            rest.discard(sink)
            right.insert(0, sink)
            continue
        best = min(sorted(rest), key=lambda v: bal(v, ins) - bal(v, outs))
        rest.discard(best)
        left.append(best)
    order = left + right
    better = True
    rounds = 0
    while better and rounds < 50:
        better = False
        rounds += 1
        for v in sorted(comp):
            i = order.index(v)
            order.pop(i)
            # 場所 k に置いたときの、逆向きの重さ。先頭に置くと、v を頼る辺が全部逆向き
            cost = sum(w[(u, v)] for u in order)
            best_k, best_c = 0, cost
            costs = [cost]
            for k, u in enumerate(order, 1):
                cost += w[(v, u)] - w[(u, v)]
                costs.append(cost)
                if cost < best_c:
                    best_k, best_c = k, cost
            if best_c < costs[i]:
                order.insert(best_k, v)
                better = True
            else:
                order.insert(i, v)
    return order


def back_edges(nodes, edges):
    """循環を解くために外すとしたらこれ、という辺。edges は {(頼る側, 頼られる側): 重さ}"""
    back = set()
    for comp in cycles(nodes, edges):
        inside = set(comp)
        sub = {(a, b): n for (a, b), n in edges.items() if a in inside and b in inside}
        pos = {v: i for i, v in enumerate(_order(comp, sub))}
        back |= {(a, b) for (a, b) in sub if pos[a] > pos[b]}
    return back


def layers(nodes, edges, back):
    """何にも頼らないものが 0。ほかは、頼っている相手の一番高い層の 1 つ上(逆向きの辺は除く)"""
    adj = defaultdict(list)
    for a, b in edges:
        if (a, b) not in back:
            adj[a].append(b)
    level = {}
    for start in sorted(nodes):
        stack = [start]
        while stack:
            v = stack[-1]
            todo = [b for b in adj[v] if b not in level]
            if v in level:
                stack.pop()
            elif todo:
                stack.extend(todo)
            else:
                level[v] = 1 + max((level[b] for b in adj[v]), default=-1)
                stack.pop()
    return level


def cuts(nodes, edges, keep=5):
    """循環の中の辺を1本だけ外したとき、循環に残るファイルの数がどう変わるか。よく減る順に keep 本"""
    nodes = sorted(nodes)
    base = cycles(nodes, edges)
    where = {v: i for i, c in enumerate(base) for v in c}
    out = []
    for a, b in sorted(edges):
        if where.get(a) is None or where.get(a) != where.get(b):
            continue
        comp = base[where[a]]
        inside = set(comp)
        sub = [e for e in edges if e != (a, b) and e[0] in inside and e[1] in inside]
        rest = [len(c) for c in cycles(comp, sub)]
        if (rest or [0])[0] < len(comp):
            out.append({"from": a, "to": b, "count": edges[(a, b)], "size": len(comp), "left": rest})
    out.sort(key=lambda c: ((c["left"] or [0])[0] - c["size"], c["from"], c["to"]))
    return out[:keep]
