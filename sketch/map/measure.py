#!/usr/bin/env python3
"""リポジトリのあるコミットの作りを数えて、JSON に書く。同じコミットと同じ引数なら、同じ結果になる。

    python3 sketch/map/measure.py --rev HEAD -o map.json
"""

import argparse
import json
import posixpath
import re
import sys
from collections import Counter, defaultdict

import graph
import source
from history import Repo, churn

LANG = {".rs": "rust", ".swift": "swift", ".py": "python", ".sh": "shell", ".ts": "typescript", ".qnt": "quint", ".als": "alloy", ".nix": "nix"}


def crates_of(blobs):
    out = {}
    for path in blobs:
        if posixpath.basename(path) == "Cargo.toml":
            m = re.search(r'^\[package\][^\[]*?^name\s*=\s*"([^"]+)"', blobs[path].decode("utf-8", "replace"), re.M | re.S)
            if m:
                out[posixpath.dirname(path)] = m.group(1)
    return out


def role_of(path):
    """product・test・build のどれか。置き場と名前の決まりだけで見分ける"""
    parts = path.split("/")
    if parts[-1] in ("Package.swift", "build.rs"):
        return "build"
    stem = parts[-1].rsplit(".", 1)[0]
    if any(p in ("tests", "Tests", "examples", "benches") for p in parts[:-1]):
        return "test"
    if parts[-1].endswith(".swift") and re.search(r"(Tests?|SelfTest\w*)$", stem):
        return "test"
    return "test" if stem.endswith(".test") else "product"


def module_of(path, paths):
    """ファイルの入るモジュール。`x.rs` と `x/` は1つにまとめる。ほかはフォルダ"""
    folder, name = posixpath.split(path)
    stem = name.rsplit(".", 1)[0]
    if name.endswith(".rs") and any(p.startswith(f"{folder}/{stem}/") for p in paths):
        return f"{folder}/{stem}"
    return folder or "."


def summarize(nodes, weights):
    """図の全体の数。weights は {(頼る側, 頼られる側): 名前の出てくる回数}"""
    loops = graph.cycles(nodes, weights)
    back = graph.back_edges(nodes, weights)
    level = graph.layers(nodes, weights, back)
    return loops, back, level


def measure(repo_path, rev="HEAD", commits=300, wide=30, min_together=3):
    repo = Repo(repo_path)
    if repo.is_shallow():
        raise SystemExit("記録が途中までしか無い(shallow)。git fetch --unshallow をしてから数える")
    sha = repo.commit(rev)
    blobs = repo.files(sha)
    paths = sorted(p for p in blobs if posixpath.splitext(p)[1] in LANG)
    text = {p: blobs[p].decode("utf-8", "replace") for p in paths}

    files = {}
    clean = {"rust": {}, "swift": {}}
    for p in paths:
        lang = LANG[posixpath.splitext(p)[1]]
        total = len(text[p].splitlines())
        inline = 0
        if lang == "rust":
            c, inline = source.split_tests(source.strip_rust(text[p]))
            clean[lang][p] = c
            code = source.count_code(c)
        elif lang == "swift":
            c = source.strip_swift(text[p])
            clean[lang][p] = c
            code = source.count_code(c)
        else:  # コメントを見分けず、空でない行を数える
            code = source.count_code(text[p])
        files[p] = {"lang": lang, "role": role_of(p), "module": module_of(p, paths), "lines": total, "code": code, "inline_test_code": inline}

    rust = source.RustGraph(clean["rust"], crates_of(blobs))
    found = {**rust.edges(), **source.swift_edges(clean["swift"])}
    weights = {e: max(1, sum(names.values())) for e, names in found.items()}

    # 循環・逆向き・層は、製品のコードどうしだけで数える(試験は何にでも頼ってよいので)
    product = sorted(p for p in paths if files[p]["role"] == "product" and files[p]["lang"] in clean)
    inside = set(product)
    core = {e: n for e, n in weights.items() if e[0] in inside and e[1] in inside}
    loops, back, level = summarize(product, core)

    log = repo.log(sha, commits)
    moves, pairs, skipped, touch = churn(log, set(paths), wide)
    pairs = [p for p in pairs if p["together"] >= min_together]
    linked = {frozenset(e) for e in weights}
    for p in pairs:
        p["linked"] = frozenset((p["a"], p["b"])) in linked

    ins, outs = Counter(b for _, b in core), Counter(a for a, _ in core)
    for p in paths:
        files[p]["layer"] = level.get(p)
        files[p]["used_by"] = ins[p]
        files[p]["uses"] = outs[p]
        files[p]["cycle"] = next((i for i, c in enumerate(loops) if p in c), None)
        files[p]["changes"] = moves[p]

    def edge(e):
        a, b = e
        top = sorted(found[e].items(), key=lambda x: (-x[1], x[0]))
        out = {"from": a, "to": b, "names": len(top), "count": weights[e], "top": [n for n, _ in top[:5]]}
        if e in core:
            out["back"] = e in back
            out["span"] = level[a] - level[b]
        return out

    # モジュールとフォルダ
    mod_edges = defaultdict(lambda: [0, 0])
    for (a, b), n in core.items():
        ma, mb = files[a]["module"], files[b]["module"]
        if ma != mb:
            mod_edges[(ma, mb)][0] += 1
            mod_edges[(ma, mb)][1] += n
    mods = sorted({files[p]["module"] for p in product})
    mw = {e: v[1] for e, v in mod_edges.items()}
    mloops, mback, mlevel = summarize(mods, mw)

    def total(members):
        # commits は足し合わせると同じコミットを2度数えるので、別に数える
        return {
            "files": len(members),
            "lines": sum(files[p]["lines"] for p in members),
            "code": sum(files[p]["code"] for p in members),
            "test_files": sum(files[p]["role"] == "test" for p in members),
        }

    folders = {}
    for p in paths:
        d = posixpath.dirname(p)
        while True:
            folders.setdefault(d or ".", []).append(p)
            if not d:
                break
            d = posixpath.dirname(d)
    folder_out = []
    for d in sorted(folders):
        members = folders[d]
        s = set(members)
        folder_out.append(
            {"path": d, **total(members), "commits": len(set().union(*(touch[p] for p in members))),
             "edges_inside": sum(a in s and b in s for a, b in core),
             "edges_out": sum(a in s and b not in s for a, b in core),
             "edges_in": sum(a not in s and b in s for a, b in core)}
        )  # fmt: skip
    module_out = []
    for m in mods:
        members = [p for p in product if files[p]["module"] == m]
        module_out.append(
            {"path": m, **total(members), "layer": mlevel[m], "commits": len(set().union(*(touch[p] for p in members))),
             "cycle": next((i for i, c in enumerate(mloops) if m in c), None)}
        )  # fmt: skip

    n, tangled = len(product), sum(map(len, loops))
    return {
        "format": 1,
        "commit": repo.info(sha),
        "settings": {"commits": commits, "wide": wide, "min_together": min_together},
        "window": {"commits": len(log), "oldest": repo.info(log[-1][0]) if log else None, "too_wide_for_pairs": skipped},
        "summary": {
            "files": len(paths), "product_files": n,
            "product_code": sum(files[p]["code"] for p in product),
            "edges": len(core),
            "density": round(len(core) / (n * (n - 1)), 4) if n > 1 else 0,
            "cycles": len(loops), "files_in_cycles": tangled,
            "largest_cycle": len(loops[0]) if loops else 0,
            "mutual_pairs": sum((b, a) in core for a, b in core if a < b),
            "back_edges": len(back), "back_count": sum(core[e] for e in back),
            "layers": 1 + max(level.values(), default=-1),
            "skipping_edges": sum(level[a] - level[b] > 1 for a, b in core if (a, b) not in back),
        },
        "files": [{"path": p, **files[p]} for p in paths],
        "folders": folder_out,
        "modules": module_out,
        "module_edges": [
            {"from": a, "to": b, "files": v[0], "count": v[1], "back": (a, b) in mback}
            for (a, b), v in sorted(mod_edges.items())
        ],
        "module_cycles": mloops,
        "edges": [edge(e) for e in sorted(weights)],
        "declared": [list(e) for e in rust.declared()],
        "cycles": loops,
        "cuts": graph.cuts(product, core),
        "pairs": pairs,
    }  # fmt: skip


def dump(data):
    """1件を1行にする(比べたときに読みやすく、大きくなりすぎないように)"""
    out = []
    for k, v in data.items():
        if isinstance(v, list) and v:
            rows = ",\n".join("  " + json.dumps(x, ensure_ascii=False) for x in v)
            out.append(f"{json.dumps(k)}: [\n{rows}\n]")
        else:
            out.append(f"{json.dumps(k)}: {json.dumps(v, ensure_ascii=False)}")
    return "{\n" + ",\n".join(out) + "\n}\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", default=".")
    ap.add_argument("--rev", default="HEAD")
    ap.add_argument("--commits", type=int, default=300, help="変わった回数を数える、直近のコミットの数(マージを除く)")
    ap.add_argument("--wide", type=int, default=30, help="これより多くのファイルを変えたコミットは、組に数えない")
    ap.add_argument("--min-together", type=int, default=3, help="一緒に変わった回数がこれより少ない組は、書かない")
    ap.add_argument("-o", "--out", default="-")
    a = ap.parse_args()
    text = dump(measure(a.repo, a.rev, a.commits, a.wide, a.min_together))
    if a.out == "-":
        sys.stdout.write(text)
    else:
        with open(a.out, "w", encoding="utf-8") as f:
            f.write(text)


if __name__ == "__main__":
    main()
