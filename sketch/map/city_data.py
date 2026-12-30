"""街の材料をそろえる:main の節目ごとに数え、名前の変わったファイルを1つの建物としてつなぐ。"""

import posixpath
import re
from collections import Counter
from concurrent.futures import ProcessPoolExecutor

import graph
import source
from history import Repo, churn
from measure import LANG, crates_of, module_of, role_of

# 中の関数と型。定数と変数は数えない
_RUST_ITEM = re.compile(r"(?<![\w.'])(?:fn|struct|enum|union|trait|type|macro_rules!)\s+[A-Za-z_]\w*")
_SWIFT_ITEM = re.compile(r"(?<![\w.])(?:(?:func|struct|class(?!\s+(?:func|var|let)\b)|enum|actor|protocol|typealias)\s+[^\s(]|init[?!]?\s*[(<])")
_OTHER_ITEM = {
    "python": re.compile(r"^\s*(?:async\s+)?(?:def|class)\s+\w+", re.M),
    "shell": re.compile(r"^\s*(?:function\s+)?[\w-]+\s*\(\)\s*[{(]", re.M),
    "typescript": re.compile(r"(?<![\w.])(?:function\*?|class|interface|type|enum)\s+\w+"),
}


def kind_of(path, lang):
    """色と屋根の印。置き場と言語だけで決める"""
    if role_of(path) == "test":
        return "test"
    if lang == "rust":
        return "rust"
    if lang == "swift":
        return "iphone" if path.startswith("ios/") else "mac"
    return "tool"


def snapshot(repo_path, sha):
    """1つの節目の数。files は {道: [行, 頼られている数, 関数と型, 循環の大きさ, 頼っている数]}"""
    blobs = Repo(repo_path).files(sha)
    paths = sorted(p for p in blobs if posixpath.splitext(p)[1] in LANG)
    clean = {"rust": {}, "swift": {}}
    code, items = {}, {}
    for p in paths:
        lang = LANG[posixpath.splitext(p)[1]]
        text = blobs[p].decode("utf-8", "replace")
        if lang == "rust":
            text, _ = source.split_tests(source.strip_rust(text))
        elif lang == "swift":
            text = source.strip_swift(text)
        if lang in clean:
            clean[lang][p] = text
        code[p] = source.count_code(text)
        rule = {"rust": _RUST_ITEM, "swift": _SWIFT_ITEM}.get(lang) or _OTHER_ITEM.get(lang)
        items[p] = len(rule.findall(text)) if rule else 0
    found = {**source.RustGraph(clean["rust"], crates_of(blobs)).edges(), **source.swift_edges(clean["swift"])}
    links = {e: max(1, sum(n.values())) for e, n in found.items()}
    product = {p for p in paths if role_of(p) == "product" and LANG[posixpath.splitext(p)[1]] in clean}
    core = {e: n for e, n in links.items() if e[0] in product and e[1] in product}
    ring = {p: len(c) for c in graph.cycles(product, core) for p in c}
    used, uses = Counter(b for _, b in core), Counter(a for a, _ in core)
    return {
        "files": {p: [code[p], used[p], items[p], ring.get(p, 0), uses[p]] for p in paths},
        "links": links,
        "core": len(core),
    }


def _snap(args):
    return snapshot(*args)


def milestones(repo, sha, steps):
    """main の節目(マージごと。マージの記録が無ければコミットごと)。多ければ、最初と最後を入れて等間隔に steps 点"""
    line = repo.git("rev-list", "--first-parent", "--reverse", sha).decode().split()
    merges = set(repo.git("rev-list", "--first-parent", "--merges", sha).decode().split())
    marks = [c for c in line if c in merges or c in (line[0], sha)] if len(merges) >= len(line) / 2 else line
    if len(marks) <= steps:
        return marks, len(marks)
    if steps < 2:
        return [sha], len(marks)
    return [marks[round(i * (len(marks) - 1) / (steps - 1))] for i in range(steps)], len(marks)


def renames(repo, a, b):
    """a から b のあいだに名前の変わったファイル {前: 後}"""
    raw = repo.git("diff", "-M50%", "-l0", "--diff-filter=R", "--name-status", "-z", "--no-ext-diff", a, b)
    f = raw.decode("utf-8", "replace").split("\0")
    return {f[i + 1]: f[i + 2] for i in range(0, len(f) - 2, 3)}


def identities(paths_at, moves):
    """節目ごとの {道: 建物の名前}。建物の名前は、そのファイルが最後に居た道。moves[i] は i から i+1 への名前の変更"""
    out = [None] * len(paths_at)
    out[-1] = {p: p for p in paths_at[-1]}
    for i in range(len(paths_at) - 2, -1, -1):
        nxt, mv, me, taken = out[i + 1], moves[i], {}, set()
        for p in sorted(paths_at[i], key=lambda p: (p not in nxt, p not in mv, p)):
            # 同じ道に残っていれば、それを同じ建物とみなす。無ければ、名前の変わった先を追う
            name = nxt[p] if p in nxt else nxt.get(mv.get(p), p)
            while name in taken:
                name += "(前の建物)"
            taken.add(name)
            me[p] = name
        out[i] = me
    return out


def gather(repo_path, rev="HEAD", steps=56, name=None, jobs=4):
    repo = Repo(repo_path)
    if repo.is_shallow():
        raise SystemExit("記録が途中までしか無い(shallow)。git fetch --unshallow をしてから数える")
    sha = repo.commit(rev)
    marks, total = milestones(repo, sha, steps)
    args = [(repo_path, m) for m in marks]
    if jobs > 1 and len(marks) > 1:
        with ProcessPoolExecutor(jobs) as pool:
            snaps = list(pool.map(_snap, args))
    else:
        snaps = [snapshot(*a) for a in args]
    ids = identities([s["files"] for s in snaps], [renames(repo, a, b) for a, b in zip(marks, marks[1:])])
    for s, who in zip(snaps, ids):
        s["files"] = {who[p]: v for p, v in s["files"].items()}
        s["links"] = {(who[a], who[b]): n for (a, b), n in s["links"].items()}

    everyone = sorted(set().union(*(s["files"] for s in snaps)))
    real = {n: n.split("(前の建物)")[0] for n in everyone}
    paths = sorted(set(real.values()))
    log = repo.log(sha, 10**6)
    _, pairs, _, _ = churn(log, set(everyone), 30)
    return {
        "name": name or posixpath.basename(repo_path.rstrip("/")),
        "marks": [
            {**repo.info(m), "files": len(s["files"]), "code": sum(v[0] for v in s["files"].values()), "links": s["core"],
             "ring": max((v[3] for v in s["files"].values()), default=0)}
            for m, s in zip(marks, snaps)
        ],
        "marks_total": total,
        "commits": len(log),
        "buildings": [
            {"path": n, "district": module_of(real[n], paths), "kind": kind_of(real[n], LANG[posixpath.splitext(real[n])[1]])}
            for n in everyone
        ],
        "snaps": snaps,
        "together": {(p["a"], p["b"]): p["strength"] for p in pairs if p["together"] >= 3},
    }  # fmt: skip
