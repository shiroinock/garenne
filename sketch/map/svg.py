"""SVG を書くための、絵に共通の部品(色・文字・重なりを避ける小物)。外の部品は使わない。"""

from html import escape

THEMES = {
    "light": {
        "bg": "#ffffff", "ink": "#191919", "sub": "#5c5c5c", "line": "#c9c9c9", "wall": "#3a3a3a", "ground": "#f3f3f1",
        "block": "#dfe3e8", "accent": "#ec4647", "tangle": "#f47230", "good": "#00886d", "soft": "#fbe3d6",
        "ramp": ["#ffffff", "#cce3fd", "#9dc8f7", "#6aabf1", "#257de0", "#1757ac"],
        "ramp_ink": ["#191919", "#191919", "#191919", "#191919", "#ffffff", "#ffffff"],
    },
    "dark": {
        "bg": "#191919", "ink": "#efefef", "sub": "#b0b0b0", "line": "#4a4a4a", "wall": "#c4c4c4", "ground": "#232323",
        "block": "#3a4048", "accent": "#eb6263", "tangle": "#e76624", "good": "#00b89a", "soft": "#4a2d1f",
        "ramp": ["#191919", "#11305c", "#0f4a96", "#1b64be", "#519ced", "#9dc8f7"],
        "ramp_ink": ["#efefef", "#efefef", "#ffffff", "#ffffff", "#191919", "#191919"],
    },
}  # fmt: skip
FONT = "'Hiragino Sans','Noto Sans CJK JP','Noto Sans JP','Yu Gothic UI','IPAPGothic',sans-serif"
STEPS = [0, 1, 4, 8, 13, 21]  # 変わった回数の段(この数以上)


def step(n):
    return max(i for i, low in enumerate(STEPS) if n >= low)


def width_of(text, size):
    """文字の幅の見積もり。字体が違っても収まるように、少し広めに見る"""
    return sum(1.0 if ord(c) > 0x2E7F else 0.62 for c in str(text)) * size


def fit(text, size, room):
    """room に収まるように、うしろを … にする。3文字も出せなければ空"""
    if width_of(text, size) <= room:
        return text
    while text and width_of(text + "…", size) > room:
        text = text[:-1]
    return text + "…" if len(text) >= 3 else ""


def label(path):
    """絵に出す名前:フォルダを省き、.rs・.swift を取る"""
    name = path.rsplit("/", 1)[-1]
    return name.rsplit(".", 1)[0] if name.endswith((".rs", ".swift")) else name


def with_parent(path):
    parts = path.split("/")
    skip = ("src", "Sources", "core", "Garenne")
    parent = next((p for p in reversed(parts[:-1]) if p not in skip), "")
    if "tests" in parts:
        parent = "tests"
    elif path.endswith("/src/server.rs"):  # server/ の親
        parent = parts[-3]
    return f"{parent}/{label(path)}" if parent else label(path)


def labels(paths):
    """絵に出す名前。同じ名前が2つ以上あるときだけ、上のフォルダ(crate など)を付ける"""
    seen = {}
    for p in paths:
        seen.setdefault(label(p), []).append(p)
    return {p: n if len(ps) == 1 else with_parent(p) for n, ps in seen.items() for p in ps}


class Svg:
    def __init__(self, w, h, theme, title, desc):
        self.w, self.h, self.t = w, h, THEMES[theme]
        self.title, self.desc = title, desc
        self.parts, self.defs = [], []

    def raw(self, s):
        self.parts.append(s)

    @staticmethod
    def _tip(tip):
        return f"<title>{escape(tip)}</title>" if tip else ""

    def rect(self, x, y, w, h, fill="none", stroke="none", sw=1, rx=0, tip="", extra=""):
        self.raw(
            f'<rect x="{x:.1f}" y="{y:.1f}" width="{max(w, 0):.1f}" height="{max(h, 0):.1f}" rx="{rx}" fill="{fill}" '
            f'stroke="{stroke}" stroke-width="{sw}" {extra}>{self._tip(tip)}</rect>'
        )

    def circle(self, x, y, r, fill="none", stroke="none", sw=1, tip="", extra=""):
        self.raw(
            f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r:.1f}" fill="{fill}" stroke="{stroke}" stroke-width="{sw}" {extra}>'
            f"{self._tip(tip)}</circle>"
        )

    def path(self, d, stroke, sw=1, fill="none", tip="", extra=""):
        self.raw(f'<path d="{d}" fill="{fill}" stroke="{stroke}" stroke-width="{sw}" {extra}>{self._tip(tip)}</path>')

    def text(self, x, y, s, size=14, fill=None, anchor="start", weight=400, halo=False):
        fill = fill or self.t["ink"]
        # 線の上に乗っても読めるように、地の色で縁を取る
        h = f' stroke="{self.t["bg"]}" stroke-width="4" stroke-linejoin="round" paint-order="stroke"' if halo else ""
        self.raw(
            f'<text x="{x:.1f}" y="{y:.1f}" font-size="{size}" fill="{fill}" text-anchor="{anchor}" '
            f'font-weight="{weight}" pointer-events="none"{h}>{escape(str(s))}</text>'
        )

    def arrow(self, x, y, dx, dy, size, fill):
        """(x, y) を先にした、向き (dx, dy) の三角"""
        n = (dx * dx + dy * dy) ** 0.5 or 1
        dx, dy = dx / n, dy / n
        bx, by = x - dx * size, y - dy * size
        s = size * 0.55
        self.path(f"M{x:.1f},{y:.1f}L{bx - dy * s:.1f},{by + dx * s:.1f}L{bx + dy * s:.1f},{by - dx * s:.1f}Z", "none", 0, fill)

    def hatch(self, name, color, gap=7, sw=1.6, angle=45):
        self.defs.append(
            f'<pattern id="{name}" width="{gap}" height="{gap}" patternUnits="userSpaceOnUse" patternTransform="rotate({angle})">'
            f'<line x1="0" y1="0" x2="0" y2="{gap}" stroke="{color}" stroke-width="{sw}"/></pattern>'
        )

    def heading(self, title, lines):
        self.text(40, 54, title, 28, weight=700)
        for i, s in enumerate(lines):
            self.text(40, 84 + i * 23, s, 15, self.t["sub"])

    def ramp_legend(self, x, y):
        self.text(x, y + 13, "直近300コミットで変わった回数", 13, self.t["sub"])
        x += 210
        for i, low in enumerate(STEPS):
            top = f"〜{STEPS[i + 1] - 1}" if i + 1 < len(STEPS) and STEPS[i + 1] - 1 > low else ("" if i + 1 < len(STEPS) else "〜")
            self.rect(x + i * 58, y, 56, 18, self.t["ramp"][i], self.t["line"])
            self.text(x + i * 58 + 28, y + 14, f"{low}{top}", 13, self.t["ramp_ink"][i], "middle")

    def out(self):
        return (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {self.w} {self.h}" width="{self.w}" height="{self.h}" '
            f'font-family="{FONT}" role="img" aria-labelledby="t d"><title id="t">{escape(self.title)}</title>'
            f'<desc id="d">{escape(self.desc)}</desc><defs>{"".join(self.defs)}</defs>'
            f'<rect width="{self.w}" height="{self.h}" fill="{self.t["bg"]}"/>\n' + "\n".join(self.parts) + "\n</svg>\n"
        )


def squarify(items, x, y, w, h):
    """面積の合計が w*h になるように敷く。items は [(鍵, 重さ)] で、重い順にそろえてから敷く"""
    items = sorted(items, key=lambda i: (-i[1], i[0]))
    total = sum(v for _, v in items) or 1
    todo = [(k, v * w * h / total) for k, v in items if v > 0]
    out = {}

    def worst(row, side):
        s = sum(a for _, a in row)
        return max(max(side * side * a / (s * s), s * s / (side * side * a)) for _, a in row)

    while todo:
        side = min(w, h)
        row = [todo.pop(0)]
        while todo and worst(row + [todo[0]], side) <= worst(row, side):
            row.append(todo.pop(0))
        s = sum(a for _, a in row)
        thick = s / side if side else 0
        pos = 0
        for k, a in row:
            length = a / thick if thick else 0
            out[k] = (x, y + pos, thick, length) if w >= h else (x + pos, y, length, thick)
            pos += length
        if w >= h:
            x, w = x + thick, w - thick
        else:
            y, h = y + thick, h - thick
    return out


def components(nodes, edges):
    """向きを見ずにつながっているかたまり"""
    near = {n: {n} for n in nodes}
    for a, b in edges:
        near[a].add(b)
        near[b].add(a)
    seen, out = set(), []
    for n in sorted(nodes):
        if n in seen:
            continue
        comp, todo = set(), [n]
        while todo:
            v = todo.pop()
            if v not in comp:
                comp.add(v)
                todo.extend(near[v])
        seen |= comp
        out.append(sorted(comp))
    return out


def tip(f):
    c = f["changes"]
    return (
        f"{f['path']}\n{f['code']} 行(コメントと空行を除く)\n{f['used_by']} ファイルから頼られ、{f['uses']} ファイルに頼る\n"
        f"変わった回数 {c['commits']}(+{c['added']} −{c['removed']})"
    )


def when(d):
    return f"{d['commit']['sha'][:7]}({d['commit']['date'][:16].replace('T', ' ')})"
