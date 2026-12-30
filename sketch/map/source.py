"""ソースの字面から、コメントと文字列を消し、宣言と「どのファイルのどの名前に頼っているか」を拾う。

コンパイラは使わない。粗さの限りは README.md の「限り」に書く。
"""

import posixpath
import re
from collections import Counter, defaultdict

FILL = "~"  # 文字列の中身を埋める字(名前に見えず、空行にもならない字)

_PLAIN = re.compile(r"[^/\"'#r\\()b]+")
_RAW = re.compile(r'b?r(#*)"')
_CHAR = re.compile(r"b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.)|[^\\'\n])'")


def _blank(text, fill=" "):
    return "".join(c if c.isspace() else fill for c in text)


def _comment_end(s, i):
    """`/*` の終わり(入れ子を数える。Rust も Swift も入れ子にできる)"""
    depth = 0
    n = len(s)
    while i < n:
        if s.startswith("/*", i):
            depth += 1
            i += 2
        elif s.startswith("*/", i):
            depth -= 1
            i += 2
            if depth == 0:
                return i
        else:
            i += 1
    return n


def strip_rust(s):
    out = []
    i, n = 0, len(s)
    while i < n:
        c = s[i]
        prev_word = i > 0 and (s[i - 1].isalnum() or s[i - 1] == "_")
        if s.startswith("//", i):
            j = s.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
        elif s.startswith("/*", i):
            j = _comment_end(s, i)
            out.append(_blank(s[i:j]))
        elif c in "br" and not prev_word and (m := _RAW.match(s, i)):
            j = s.find('"' + m.group(1), m.end())
            j = n if j < 0 else j + 1 + len(m.group(1))
            out.append(_blank(s[i:j], FILL))
        elif c == '"':
            j = i + 1
            while j < n and s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            j = min(j + 1, n)
            out.append(_blank(s[i:j], FILL))
        elif c == "'" and (m := _CHAR.match(s, i)):
            j = m.end()
            out.append(FILL * (j - i))
        else:
            m = _PLAIN.match(s, i)
            j = m.end() if m else i + 1
            out.append(s[i:j])
        i = j
    return "".join(out)


def strip_swift(s):
    """`\\( … )` の中は式なので残す"""
    out = []
    n = len(s)

    def string(i):
        hashes = 0
        while s[i] == "#":
            hashes += 1
            i += 1
        quote = '"""' if s.startswith('"""', i) else '"'
        end = quote + "#" * hashes
        esc = "\\" + "#" * hashes
        out.append(FILL * (hashes + len(quote)))
        i += len(quote)
        while i < n:
            if s.startswith(end, i):
                out.append(FILL * len(end))
                return i + len(end)
            if s.startswith(esc + "(", i):
                out.append(" " * len(esc) + "(")
                i = code(i + len(esc) + 1, True)
            elif s.startswith(esc, i):
                k = min(len(esc) + 1, n - i)
                out.append(_blank(s[i : i + k], FILL))
                i += k
            else:
                if s[i] == "\n" and len(quote) == 1:
                    return i  # 閉じていない1行の文字列。次の行からやり直す
                out.append(s[i] if s[i].isspace() else FILL)
                i += 1
        return n

    def code(i, inside):
        depth = 1
        while i < n:
            c = s[i]
            if s.startswith("//", i):
                j = s.find("\n", i)
                j = n if j < 0 else j
                out.append(" " * (j - i))
                i = j
            elif s.startswith("/*", i):
                j = _comment_end(s, i)
                out.append(_blank(s[i:j]))
                i = j
            elif c == '"' or (c == "#" and re.match(r'#+"', s[i : i + 8])):
                i = string(i)
            else:
                out.append(c)
                i += 1
                if inside and c == "(":
                    depth += 1
                elif inside and c == ")":
                    depth -= 1
                    if depth == 0:
                        return i
        return n

    code(0, False)
    return "".join(out)


def count_code(clean):
    return sum(1 for line in clean.split("\n") if line.strip())


# ---------------------------------------------------------------- Rust

_CFG_TEST = re.compile(r"#\s*\[\s*cfg\s*\(\s*(?:test\s*\)|all\s*\(\s*test\b)[^\]]*\]")


def split_tests(clean):
    """`#[cfg(test)]` の付いた項目を空白にしたものと、消した行の数"""
    cut = 0
    pos = 0
    while m := _CFG_TEST.search(clean, pos):
        i = m.end()
        depth = 0
        while i < len(clean):
            c = clean[i]
            if c in "([{":
                depth += 1
            elif c in ")]}":
                depth -= 1
                if depth == 0 and c == "}":
                    i += 1
                    break
            elif c == ";" and depth == 0:
                i += 1
                break
            i += 1
        part = clean[m.start() : i]
        cut += count_code(part)
        clean = clean[: m.start()] + _blank(part) + clean[i:]
        pos = i
    return clean, cut


_USE = re.compile(r"(?<![\w.])((?:pub\s*(?:\([^)]*\)\s*)?)?)use\s+([^;]+);")
_MOD_DECL = re.compile(r"(?<![\w.])mod\s+(\w+)\s*;")
_MOD_OPEN = re.compile(r"(?<![\w.])mod\s+(\w+)\s*\{")
# `const fn x` は fn のほうで拾う。`&'static str` の static は宣言ではない
_ITEM = re.compile(
    r"(?<![\w.'])(?:fn|struct|enum|union|trait|type|const(?!\s+(?:unsafe\s+|extern\s+\S+\s+)*fn\b)"
    r"|static(?:\s+mut)?|macro_rules!)\s+(\w+)"
)
_PUB = re.compile(r"\bpub\s*(?:\([^)]*\)\s*)?(?:(?:const|async|unsafe|extern|~+)\s+)*$")
_PATH = re.compile(r"(?<![\w.:])(?:::\s*)?[A-Za-z_]\w*(?:\s*::\s*[A-Za-z_]\w*)*")


def expand_use(text):
    """`a::{b, c::{self, d as e}, f::*}` を [(道, 呼び名)] に開く。呼び名 `*` は glob"""
    text = re.sub(r"\s+", " ", text).strip()

    def split(t):
        depth, start, parts = 0, 0, []
        for i, c in enumerate(t):
            if c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
            elif c == "," and depth == 0:
                parts.append(t[start:i])
                start = i + 1
        parts.append(t[start:])
        return [p.strip() for p in parts if p.strip()]

    out = []

    def walk(prefix, t):
        if "{" in t:
            head, rest = t.split("{", 1)
            rest = rest[: rest.rfind("}")]
            pre = prefix + [x.strip() for x in head.split("::") if x.strip()]
            for p in split(rest):
                walk(pre, p)
            return
        name = None
        if " as " in t:
            t, name = (x.strip() for x in t.split(" as ", 1))
        path = prefix + [x.strip() for x in t.split("::") if x.strip()]
        if path and path[-1] == "self" and len(path) > 1:
            path = path[:-1]
        if path:
            out.append((path[:-1], "*") if path[-1] == "*" else (path, name or path[-1]))

    walk([], text)
    return out


class _Module:
    def __init__(self, path, parent, name):
        self.path, self.parent, self.name = path, parent, name
        self.children = {}
        self.items = {}  # 名前 → 外から見えるか(pub が付いているか)
        self.uses = []
        self.body = ""


def _top_items(clean):
    """波かっこの外で宣言された名前(impl の中の関数などは入れない)。中身のある mod の中は、外と同じに扱う"""
    depth = 0
    skip = []
    out = {}
    marks = [(m.start(), 0, m) for m in _ITEM.finditer(clean)]
    marks += [(m.end() - 1, 1, m) for m in _MOD_OPEN.finditer(clean)]
    opens = {p for p, k, _ in marks if k == 1}
    at = {p: m for p, k, m in marks if k == 0}
    for m in re.finditer(r"[{}]|(?<![\w.'])(?:fn|struct|enum|union|trait|type|const|static|macro_rules!)", clean):
        i = m.start()
        c = clean[i]
        if c == "{":
            skip.append(i in opens)
            depth += 0 if i in opens else 1
        elif c == "}":
            if skip and not skip.pop():
                depth -= 1
        elif depth == 0 and i in at:
            name = at[i].group(1)
            out[name] = out.get(name, False) or bool(_PUB.search(clean[max(0, i - 80) : i]))
    return out


def _inline_depth(clean):
    """それぞれの場所が、中身のある mod のいくつ内側か(super の数を引くため)"""
    spans = []
    for m in _MOD_OPEN.finditer(clean):
        depth, i = 0, m.end() - 1
        while i < len(clean):
            if clean[i] == "{":
                depth += 1
            elif clean[i] == "}":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        spans.append((m.end(), i))
    return lambda p: sum(1 for a, b in spans if a <= p < b)


class RustGraph:
    """Rust の mod の木を作り、名前を、宣言したファイルまで引く"""

    def __init__(self, files, crates):
        # files: {path: コメントと試験を除いた中身}  crates: {フォルダ: crate の名前}
        self.files = files
        self.modules = {}
        self.libs = {}
        for folder, name in sorted(crates.items()):
            roots = [p for p in files if self._is_root(folder, p)]
            for p in sorted(roots):
                m = self._load(p, None, "crate", True)
                if p == posixpath.join(folder, "src/lib.rs"):
                    self.libs[name.replace("-", "_")] = m

    @staticmethod
    def _is_root(folder, p):
        rel = p[len(folder) + 1 :] if folder and p.startswith(folder + "/") else (p if not folder else None)
        return rel is not None and bool(
            re.fullmatch(
                r"src/(lib|main)\.rs|build\.rs|src/bin/[^/]+(/main)?\.rs"
                r"|(tests|examples|benches)/([^/]+\.rs|[^/]+/main\.rs)",
                rel,
            )
        )

    def _load(self, path, parent, name, root=False):
        m = _Module(path, parent, name)
        self.modules.setdefault(path, m)
        clean = self.files[path]
        inline = _inline_depth(clean)
        m.items = _top_items(clean)
        for u in _USE.finditer(clean):
            for p, alias in expand_use(u.group(2)):
                m.uses.append((p, alias, inline(u.start()), bool(u.group(1).strip())))
        m.body = _USE.sub(lambda u: _blank(u.group(0)), clean)
        m.inline = inline
        base = posixpath.dirname(path)
        stem = posixpath.basename(path)[:-3]
        if not root and stem != "mod":
            base = posixpath.join(base, stem)
        for d in _MOD_DECL.finditer(clean):
            for c in (f"{base}/{d.group(1)}.rs", f"{base}/{d.group(1)}/mod.rs"):
                if c in self.files and c not in self.modules:
                    m.children[d.group(1)] = self._load(c, m, d.group(1))
                    break
        return m

    def _root(self, m):
        while m.parent:
            m = m.parent
        return m

    def resolve(self, m, path, inline=0, seen=None):
        """道が指すもの。('mod', モジュール) か ('item', モジュール, 名前) か None(標準や外の部品)"""
        seen = seen or frozenset()
        path = list(path)
        first = path[0]
        if first in ("crate", "self", "super", "Self"):
            if first == "Self":
                return None
            cur = self._root(m) if first == "crate" else m
            if first == "super":
                while path and path[0] == "super":
                    path.pop(0)
                    if inline:
                        inline -= 1
                    elif cur.parent:
                        cur = cur.parent
                    else:
                        return None
            else:
                path.pop(0)
            found = ("mod", cur)
        else:
            found = self.lookup(m, first, seen)
            path.pop(0)
            if not found and first in self.libs:
                found = ("mod", self.libs[first])
            if not found:
                return None
        while path and found and found[0] == "mod":
            nxt = self.lookup(found[1], path[0], seen, m)
            if not nxt:
                return found
            found = nxt
            path.pop(0)
        return found

    @staticmethod
    def _sees_private(viewer, m):
        while viewer:
            if viewer is m:
                return True
            viewer = viewer.parent
        return False

    def lookup(self, m, name, seen=frozenset(), viewer=None):
        """モジュール m の中の名前。宣言・子の mod・use・glob の順。

        viewer は見ている側のモジュール。m の子孫でなければ、pub の付かないものは見えない。
        """
        key = (id(m), name)
        if key in seen:
            return None
        seen = seen | {key}
        viewer = viewer or m
        private = self._sees_private(viewer, m)
        if name in m.children:
            return ("mod", m.children[name])
        if name in m.items and (private or m.items[name]):
            return ("item", m, name)
        for p, alias, inline, pub in m.uses:
            if alias != name or not (private or pub):
                continue
            if p != [name]:
                return self.resolve(m, p, inline, seen)
            if name in self.libs:
                return ("mod", self.libs[name])
        for p, alias, inline, pub in m.uses:
            if alias == "*" and p and (private or pub):
                r = self.resolve(m, p, inline, seen)
                if r and r[0] == "mod" and r[1] is not m:
                    got = self.lookup(r[1], name, seen, viewer)
                    if got:
                        return got
        return None

    def edges(self):
        """{(頼る側, 頼られる側): {名前: 出てくる回数}}"""
        out = defaultdict(Counter)
        for path in sorted(self.modules):
            m = self.modules[path]
            cache = {}

            def find(parts, inline):
                k = (tuple(parts), inline if parts[0] == "super" else 0)
                if k not in cache:
                    cache[k] = self.resolve(m, parts, inline)
                return cache[k]

            def add(r, n):
                if not r or r[1] is m:
                    return
                label = r[2] if r[0] == "item" else r[1].name
                out[(path, r[1].path)][label] += n

            for p, alias, inline, _ in m.uses:
                if alias != "*" and p:
                    add(find(p, inline), 0)  # 辺だけ。回数は、下で本文から数える
            for t in _PATH.finditer(m.body):
                parts = [x.strip() for x in t.group(0).split("::") if x.strip()]
                after = m.body[t.end() : t.end() + 1]
                if len(parts) == 1:
                    w = parts[0]
                    # 小文字だけの名前は、変数と見分けられないので、呼び出しの形のときだけ数える
                    if not w[0].isupper() and after not in ("(", "!"):
                        continue
                    before = m.body[max(0, t.start() - 8) : t.start()]
                    if re.search(r"\b(fn|mod|struct|enum|trait|type|let|const)\s+$", before):
                        continue
                add(find(parts, m.inline(t.start())), 1)
        return out

    def declared(self):
        """`mod x;` の親子(頼っていることとは別に持つ)"""
        return sorted((m.path, c.path) for m in self.modules.values() for c in m.children.values())


# ---------------------------------------------------------------- Swift

_SWIFT_TYPE = re.compile(
    r"(?<![\w.])((?:(?:public|open|internal|package|private|fileprivate|final|indirect|nonisolated)\s+)*)"
    r"(?:struct|class|enum|actor|protocol|typealias)\s+([A-Z]\w*)"
)
_SWIFT_NAME = re.compile(r"(?<![\w.])[A-Z]\w*")
_SWIFT_IMPORT = re.compile(r"^\s*(?:@\w+\s+)*import\s+(\w+)", re.M)


def swift_target(path):
    m = re.match(r"(.*?)(Sources|Tests)/([^/]+)/", path)
    return m.group(0) if m else posixpath.dirname(path) + "/"


def swift_edges(files):
    """型の名前が出てくるかだけを見る。一番外側で宣言した型だけを、宛て先にする"""
    by_target = defaultdict(lambda: defaultdict(set))
    own, names = {}, {}
    for path in sorted(files):
        clean = files[path]
        own[path] = {m.group(2) for m in _SWIFT_TYPE.finditer(clean)}
        depth, last = 0, 0
        for m in _SWIFT_TYPE.finditer(clean):
            part = clean[last : m.start()]
            depth += part.count("{") - part.count("}")
            last = m.start()
            if depth == 0 and "private" not in m.group(1):
                by_target[swift_target(path)][m.group(2)].add(path)
        names[path] = Counter(_SWIFT_NAME.findall(clean))
    out = defaultdict(Counter)
    for path in sorted(files):
        me = swift_target(path)
        imports = set(_SWIFT_IMPORT.findall(files[path]))
        top = path.split("/")[0] + "/"
        near = [t for t in sorted(by_target) if t != me and t.rstrip("/").split("/")[-1] in imports]
        # import が無くても、同じアプリのフォルダの Sources は一緒に組み立てることがある(ios/App と ios/Kit)
        near += [t for t in sorted(by_target) if t != me and t not in near and t.startswith(top) and "Sources/" in t]
        for name, n in sorted(names[path].items()):
            if name in own[path]:
                continue
            for t in [me] + near:
                hit = by_target[t].get(name)
                if hit:
                    if len(hit) == 1:  # 同じ名前が2か所にあれば、決められないので数えない
                        out[(path, next(iter(hit)))][name] += n
                    break
    return out
