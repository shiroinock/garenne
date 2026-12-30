#!/usr/bin/env python3
"""ファイルごとの「最悪の段」の表を引く道具(読むだけ。マージの動きは何も変えない)。

  risk.py check            表が全部のファイルを覆っているか、軽い段のファイルに段を越える力が無いか。だめなら 1 で終わる
  risk.py of <道>…         その変更の段と、決めたファイル
  risk.py diff <前> <後>   2つのコミットの間の変更の段
  risk.py count            段ごとのファイルの数と、迷ったもの
  risk.py blind            見張りの目の届かないところ:段3・4 なのに、力が1つも見つからないファイル
  risk.py write            history.md と mixed.md を書き出し直す(main の、マージ済みの PR の全部に当てる)
"""

import re
import subprocess
import sys
import tomllib
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import powers  # noqa: E402

UNKNOWN = 4
# 過去に当てる終わり。main が進んでも、同じ表ができるように止めておく
UNTIL = "9d6f620"


ROOT = Path(subprocess.run(["git", "-C", str(HERE), "rev-parse", "--show-toplevel"], check=True, capture_output=True, text=True).stdout.strip())


def git(*args):
    # 道はリポジトリの頭から書くので、そこで動かす
    return subprocess.run(["git", "-C", str(ROOT), *args], check=True, capture_output=True).stdout


def load(name):
    return tomllib.loads((HERE / name).read_text())


class Table:
    def __init__(self, rows):
        self.rows = rows
        self.folders = sorted((k for k in rows if k.endswith("/")), key=len, reverse=True)

    def key(self, path):
        if path in self.rows and not path.endswith("/"):
            return path
        return next((f for f in self.folders if path.startswith(f)), None)

    def tier(self, path):
        k = self.key(path)
        return self.rows[k]["tier"] if k else UNKNOWN

    def worst(self, paths):
        """いちばん重い段と、それを決めたファイル。変更が無ければ段1"""
        paths = sorted(set(paths))
        top = max((self.tier(p) for p in paths), default=1)
        return top, [p for p in paths if self.tier(p) == top]

    def problems(self, tracked):
        out = [f"表に無い(段{UNKNOWN} とみなす): {p}" for p in tracked if not self.key(p)]
        for k, r in self.rows.items():
            if r.get("tier") not in (1, 2, 3, 4) or not str(r.get("why", "")).strip():
                out.append(f"段かわけが無い: {k}")
            elif set(r) - {"tier", "why", "doubt"}:
                out.append(f"知らない項目がある: {k}")
            if k.endswith("/"):
                if r.get("tier", 0) < 3:
                    out.append(f"フォルダでまとめてよいのは段3・4だけ(軽い段は1つずつ書く): {k}")
                if not any(p.startswith(k) for p in tracked):
                    out.append(f"もう無いフォルダ: {k}")
            elif k not in tracked:
                out.append(f"もう無いファイル: {k}")
        return out


def table():
    return Table(load("tiers.toml"))


def tree():
    """追っているファイルの、いま手元にある中身と種類"""
    files, modes = {}, {}
    for row in git("ls-files", "-s", "-z").decode().split("\0"):
        if row:
            meta, path = row.split("\t", 1)
            modes[path] = meta.split()[0]
            try:
                files[path] = (ROOT / path).read_text()
            except (UnicodeDecodeError, OSError):
                files[path] = None
    return files, modes


def crossings(t, files, modes, allow):
    """段を越える力のうち、わけを書いた例外でないもの。同じ力は1行にまとめる。もう合わない例外も出す"""
    seen = {}
    for h in powers.scan(files, t.tier, modes):
        seen.setdefault((h.path, h.name), []).append(h)
    bad = []
    for path, a in allow.items():
        if not str(a.get("why", "")).strip():
            bad.append(f"例外のわけが無い: {path}")
        for name in [*a.get("any", []), *a.get("count", {})]:
            if (path, name) not in seen:
                bad.append(f"もう当たらない例外: {path}: {name}")
    for (path, name), hits in seen.items():
        a = allow.get(path, {})
        n = a.get("count", {}).get(name, 0)
        if name in a.get("any", []) or n == len(hits):
            continue
        more = f"。例外は {n} か所と書いてあるが、{len(hits)} か所ある" if n else ""
        at = "・".join(str(h.line) for h in hits[:5])
        bad.append(f"段{t.tier(path)} を越える力: {path}:{at}: {name}({hits[0].why}{more})")
    return bad


def changed(a, b):
    """名前を変えたものは、前と後の両方が出る"""
    raw = git("diff", "--name-only", "--no-renames", "-z", a, b).decode()
    return [p for p in raw.split("\0") if p]


# ---------------------------------------------------------------- 過去の PR


def merged():
    """main の、マージ済みの PR:(番号, マージのコミット, 題)"""
    out = []
    for row in git("log", "--first-parent", "--merges", "--format=%H%x1f%s%x1f%b%x1e", UNTIL).decode().split("\x1e"):
        if m := re.match(r"\s*(\w{40})\x1fMerge pull request #(\d+) from \S+\x1f(.*)", row, re.S):
            out.append((int(m[2]), m[1], m[3].strip().split("\n")[0]))
    return out


def lines(a, b, path):
    """変わった行の範囲:(前の行の組, 後の行の組)"""
    raw = git("diff", "-U0", "--no-renames", "--no-color", a, b, "--", path).decode(errors="replace")
    old, new = set(), set()
    for m in re.finditer(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", raw, re.M):
        old |= set(range(int(m[1]), int(m[1]) + int(m[2] or 1)))
        new |= set(range(int(m[3]), int(m[3]) + int(m[4] or 1)))
    return old, new


def spans(path, text, names):
    """軽い側の名前(関数・型・見出し)の行の番号"""
    rows = text.split("\n")
    out = set()
    if path.endswith(".md"):
        for n in names:
            if n in rows:
                i = rows.index(n)
                level = len(n) - len(n.lstrip("#"))
                fence, j = False, i + 1
                while j < len(rows):
                    fence ^= rows[j].startswith("```")
                    if not fence and re.match(rf"#{{1,{level}}} ", rows[j]):
                        break
                    j += 1
                out |= set(range(i + 1, j + 1))
        return out
    rust = path.endswith(".rs")
    clean = powers.strip_rust(text) if rust else powers.strip_swift(text)
    # 呼び出しではなく、宣言だけに当てる
    kinds = r"(?:fn|struct|enum|impl|trait|type|const|static|mod)" if rust else r"(?:func|struct|class|enum|actor|protocol|extension|var|let|init)"

    def find(name, a, b):
        head, _, rest = name.partition(".")
        if " " in name:
            pat = r"\b" + r"\s+".join(map(re.escape, name.split())) + r"\b"
        else:
            pat = rf"\b{kinds}\s+(?:<[^>]*>\s*)?{re.escape(head)}\b"
        for m in re.finditer(pat, clean[a:b]):
            i, j = powers.body(clean, a + m.end())
            if " " not in name and re.match(r"(?:var|let|const|static)\b", m.group(0)):
                # `let x = …` の1行。中かっこが同じ行で開いていなければ、その行だけ
                eol = clean.find("\n", a + m.end())
                if "{" not in clean[a + m.end() : eol]:
                    j = eol
            if rest:
                yield from find(rest, i, j)
            else:
                yield a + m.start(), j

    for n in names:
        for i, j in find(n, 0, len(clean)):
            a, b = clean.count("\n", 0, i), clean.count("\n", 0, j)
            # すぐ上の説明と印も、同じものに数える
            while a > 0 and re.match(r"\s*(//|#\[|@)", rows[a - 1]):
                a -= 1
            out |= set(range(a + 1, b + 2))
    return out


def neutral(path, text):
    """どちらの側とも数えない行:空行・読み込み・Rust の試験"""
    rows = text.split("\n")
    out = {i for i, l in enumerate(rows, 1) if not l.strip() or re.match(r"\s*(?:pub\s+)?(?:use|import)\s", l)}
    if path.endswith(".rs"):
        c = powers.strip_rust(text)
        for m in re.finditer(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*mod\s+\w+", c):
            _, j = powers.body(c, m.end())
            out |= set(range(c.count("\n", 0, m.start()) + 1, c.count("\n", 0, j) + 2))
    return out


def side(a, b, path, names):
    """この PR が、そのファイルの軽い側を触ったか:(少しでも触った, 軽い側だけを触った)"""
    old, new = lines(a, b, path)
    touched, only = False, bool(old | new)
    for rev, rows in ((a, old), (b, new)):
        if not rows:
            continue
        try:
            text = git("show", f"{rev}:{path}").decode()
        except (subprocess.CalledProcessError, UnicodeDecodeError):
            return False, False
        inside = spans(path, text, names)
        only &= not rows - inside - neutral(path, text)
        touched |= bool(rows & inside)
    return touched, touched and only


def meets(a, b, path, only, mixed):
    """候補の、変わり方の条件に合うか"""
    if only is None:
        return True
    if only == "headings":
        return side(a, b, path, mixed[path]["names"])[1]
    raw = git("diff", "-U0", "--no-renames", "--no-color", a, b, "--", path).decode(errors="replace")
    rows = [l for l in raw.split("\n") if re.match(r"[+-](?!\+\+ |-- )", l)]
    if only == "added":
        return bool(rows) and all(l[0] == "+" for l in rows)
    if only == "mods":
        return bool(rows) and all(re.fullmatch(r"[+-]\s*((pub(\(crate\))? )?mod \w+;|//.*)?", l) for l in rows)
    raise ValueError(only)


def cell(s):
    return s.replace("|", "\\|")


def write():
    t, mixed, asks = table(), load("mixed.toml"), load("candidates.toml")
    tracked = set(tree()[0])
    prs = []
    for n, sha, title in merged():
        files = changed(f"{sha}^1", sha)
        sides = {p: side(f"{sha}^1", sha, p, mixed[p]["names"]) for p in files if p in mixed}
        free = {k: {p for p in files if p in c["paths"] and meets(f"{sha}^1", sha, p, c.get("only"), mixed)} for k, c in asks.items()}
        prs.append((n, title, files, sides, free))
    history(t, tracked, prs, asks)
    buildings(t, mixed, prs)


def history(t, tracked, prs, asks):
    rows, count, gone_only = [], Counter(), 0
    decided = Counter()
    small = Counter()
    for n, title, files, *_ in prs:
        top, by = t.worst(files)
        count[top] += 1
        gone = [p for p in by if p not in tracked and not t.key(p)]
        gone_only += top == 4 and len(gone) == len(by)
        decided.update(by if top == 4 else [])
        small[len(by) if top == 4 else 0] += 1
        show = "・".join(f"`{p}`" + ("(いまは無い)" if p in gone else "") for p in by[:3])
        rows.append(f"| #{n} | {cell(title)} | {top} | {show}{f' ほか{len(by) - 3}' if len(by) > 3 else ''} |")
    def freed(which):
        got = 0
        for _, _, files, _, free in prs:
            drop = set().union(*(free[k] for k in which))
            got += t.worst(files)[0] == 4 and t.worst([p for p in files if p not in drop])[0] < 4
        return got

    # 迷ったものの段を、全部1つ軽くしたときの見え方(決めたのではなく、迷いがどれだけ効くかを見るため)
    lean = Table({k: {**r, "tier": r["tier"] - 1} if "doubt" in r else r for k, r in t.rows.items()})
    leaned = Counter(lean.worst(f)[0] for _, _, f, *_ in prs)

    s = [
        "# 過去の PR に当てた結果",
        "",
        "`python3 sketch/risk/risk.py write` が書いたもの(手で直さない)。",
        "",
        f"main のマージ済みの PR {len(prs)} 本(#{min(p[0] for p in prs)}〜#{max(p[0] for p in prs)})。マージのコミットと、その1つめの親との差分に、いまの表を当てた。",
        "",
        "| 段 | 本数 | 迷ったものを全部1つ軽くすると |",
        "|---|---|---|",
        *[f"| {k} | {count[k]} | {leaned[k]} |" for k in (1, 2, 3, 4)],
        "",
        f"- 段4 のうち、決めたのが、いまは無いファイル(消したか名前を変えた。表に無いので段4)だけのもの:{gone_only} 本",
        f"- 段4 のうち、決めたファイルが1つだけのもの:{small[1]} 本、2つのもの:{small[2]} 本",
        "",
        "## 段4 を決めたファイル(多い順に 15)",
        "",
        "| ファイル | 本数 |",
        "|---|---|",
        *[f"| `{p}` | {n} |" for p, n in sorted(decided.items(), key=lambda x: (-x[1], x[0]))[:15]],
        "",
        "## 段4 の中で、聞かなくてよいと言えそうなまとまり",
        "",
        "`candidates.toml` に書いた候補(決めていない)。認めたとして、段4 でなくなる PR の数。",
        "",
        "| まとまり | 当たる PR | これだけ認めると | わけ |",
        "|---|---|---|---|",
        *[f"| {c['title']} | {sum(bool(f[k]) for *_, f in prs)} | {freed({k})} | {cell(c['why'])} |" for k, c in asks.items()],
        f"| 全部 | {sum(any(f.values()) for *_, f in prs)} | {freed(set(asks))} | |",
        "",
        "## PR ごと",
        "",
        "| 番号 | 題 | 段 | 決めたファイル |",
        "|---|---|---|---|",
        *rows,
    ]
    (HERE / "history.md").write_text("\n".join(s) + "\n")


def buildings(t, mixed, prs):
    def down(paths):
        """この混ざったファイルを全部分けていたら、段2 以下に下がった PR の数"""
        got = 0
        for _, _, files, sides, _ in prs:
            rest = [p for p in files if not (p in paths and sides[p][1])]
            got += t.worst(files)[0] > 2 and len(rest) < len(files) and t.worst(rest)[0] <= 2
        return got

    seen = {p: sum(p in f for _, _, f, *_ in prs) for p in mixed}
    order = sorted(mixed, key=lambda p: (-seen[p], p))
    top = order[:15]
    s = [
        "# 混ざっている建物",
        "",
        "`python3 sketch/risk/risk.py write` が、`mixed.toml` と過去の PR から書いたもの(手で直さない)。分ける作業は、していない。",
        "",
        f"1つのファイルに、軽い段の仕事と重い段の仕事が同居しているもの {len(mixed)} 件のうち、よく触られる順に 15 件(過去の PR {len(prs)} 本)。",
        "",
        "- **軽い側も**:その PR が、そのファイルの軽い側を少しでも触っていた本数",
        "- **軽い側だけ**:その PR が、そのファイルの軽い側だけを触っていた本数。分けていれば、そのファイルが段を重くしなかった",
        "- **段2 に下がる**:そのファイルだけを分けていたら、PR 全体が段2 以下になった本数",
        "",
        "| ファイル | いまの段 | 触った PR | 軽い側も | 軽い側だけ | 段2 に下がる | 軽い側 | 重い側 | 分ける所 |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    for p in top:
        x = mixed[p]
        some, only = (sum(p in d and d[p][i] for _, _, _, d, _ in prs) for i in (0, 1))
        s.append(f"| `{p}` | {t.tier(p)} | {seen[p]} | {some} | {only} | {down({p})} | {cell(x['light'])} | {cell(x['heavy'])} | {cell(x['cut'])} |")
    s += [
        "",
        f"15 件を全部分けていたら、段2 以下に下がった PR:**{down(set(top))} 本**。{len(mixed)} 件を全部分けていたら:**{down(set(mixed))} 本**。",
        "",
        "数え方:変わった行が、前と後の版の、軽い側の関数・型・見出し(`mixed.toml` の `names`)の中だけにあるかを見る。空行・読み込みの行・Rust の試験は数えない。昔の版で名前が違えば、重い側と数える(少なめに出る)。",
    ]
    (HERE / "mixed.md").write_text("\n".join(s) + "\n")


def main(argv):
    cmd, args = (argv[0], argv[1:]) if argv else ("", [])
    if cmd == "check":
        t, (files, modes) = table(), tree()
        bad = t.problems(list(files))
        bad += crossings(t, files, modes, load("allow.toml"))
        print("\n".join(bad) or f"通った({len(files)} 個のファイル)")
        return bool(bad)
    if cmd in ("of", "diff") and args:
        t = table()
        top, by = t.worst(args if cmd == "of" else changed(*args))
        print(f"段{top}")
        for p in by:
            k = t.key(p)
            print(f"  {p}: {t.rows[k]['why'] if k else '表に無い'}")
        return 0
    if cmd == "count":
        t, (files, _) = table(), tree()
        n = Counter(t.tier(p) for p in files)
        print(f"全部で {len(files)} 個")
        for k in (1, 2, 3, 4):
            print(f"段{k}: {n[k]}")
        print(f"迷った印: {sum('doubt' in r for r in t.rows.values())}")
        return 0
    if cmd == "blind":
        t, (files, _) = table(), tree()
        missed, all_ = powers.silent(files, t.tier)
        print(f"段3・4 の Rust と Swift {all_} 個のうち、もし軽い段と書いてあっても何も当たらないもの: {len(missed)} 個")
        print("\n".join(f"  {p}" for p in missed))
        return 0
    if cmd == "write":
        write()
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
