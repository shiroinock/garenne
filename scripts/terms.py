#!/usr/bin/env python3
"""使わないと決めた言葉(docs/terms.toml)が、新しく書いた文に無いかを見る。Python 3.11 以上の標準ライブラリだけで動く。

  scripts/terms.py --base origin/main    その ref から分かれたあとに足した行だけを見る(コミットしていない変更も)
  scripts/terms.py --text -              標準入力の文を見る

言葉があれば 1、確かめられなければ 2 で終わる(読めない・ref が無い・表が壊れているときに、通ったことにしない)。
"""

import argparse
import pathlib
import re
import subprocess
import sys

TABLE = pathlib.Path(__file__).resolve().parent.parent / "docs/terms.toml"
KATAKANA = "[ァ-ヴー]"
# 数える所を絞る言葉の、前に来てはいけない文字と、後ろに来てよい助詞(文字でないものと、行の終わりもよい)。crates/garenne/src/terms.rs と同じ
JOINED = "[一-龠々ァ-ヶー]"
KINDS = {None: ("", ""), "alone": (JOINED, "のをがにはでともへやかよだな"), "noun": ("", "をがはのにでともへ")}
HUNK = re.compile(rb"@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")


class Unchecked(Exception):
    """確かめられなかった"""


def load(path):
    """表を読む。同じ決まりを、crates/garenne/src/terms.rs でも見る"""
    try:
        import tomllib
    except ImportError as e:
        raise Unchecked("Python 3.11 以上が要る") from e
    try:
        table = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise Unchecked(f"用語の表を読めない: {path}: {e}") from e
    terms = table.get("term")
    if set(table) != {"term"} or not isinstance(terms, list) or not terms:
        raise Unchecked(f"用語の表に、[[term]] だけが1つ以上並んでいない: {path}")
    seen = set()
    for n, t in enumerate(terms, 1):
        at = f"用語の表の {n} 件目: {path}"
        if not isinstance(t, dict) or not {"avoid", "instead", "ok"} <= set(t) <= {"avoid", "instead", "ok", "kind"}:
            raise Unchecked(f"avoid・instead・ok の3つが揃っていないか、ほかの項目がある({at})")
        if not all(isinstance(t[k], str) and t[k].strip() for k in ("avoid", "instead")):
            raise Unchecked(f"avoid か instead が、空か文字列でない({at})")
        if not isinstance(t["ok"], list) or not all(isinstance(o, str) and t["avoid"] in o for o in t["ok"]):
            raise Unchecked(f"ok が、avoid の入った言葉の並びでない({at})")
        if "kind" in t and t["kind"] not in ("alone", "noun"):
            raise Unchecked(f"kind が、alone でも noun でもない({at})")
        if t["avoid"] in seen:
            raise Unchecked(f"「{t['avoid']}」が2回ある({at})")
        seen.add(t["avoid"])
    return terms


def places(text, word):
    """重なるものも含めた、出てくる所"""
    at = text.find(word)
    while at >= 0:
        yield at, at + len(word)
        at = text.find(word, at + 1)


def find(text, terms):
    """`text` にある、使わない言葉"""
    out = []
    for t in terms:
        word = t["avoid"]
        fine = [p for o in t["ok"] for p in places(text, o)]
        whole = re.fullmatch(KATAKANA + "+", word)
        before, after = KINDS[t.get("kind")]
        for a, b in places(text, word):
            if any(x <= a and b <= y for x, y in fine):
                continue
            if whole and any(re.fullmatch(KATAKANA, c) for c in (text[a - 1 : a], text[b : b + 1])):
                continue
            if before and re.fullmatch(before, text[a - 1 : a]):
                continue
            c = text[b : b + 1]
            if after and c not in after and (c.isalnum() or re.fullmatch(JOINED, c)):
                continue
            out.append(t)
            break
    return out


def git(*args):
    try:
        r = subprocess.run(["git", *args], capture_output=True)
    except OSError as e:
        raise Unchecked(f"git を動かせない: {e}") from e
    if r.returncode:
        raise Unchecked(f"git が失敗した: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout


def added(base):
    """`base` から分かれたあとに足した行を、(リポジトリの場所, ファイル, 行の番号, 中身) で出す"""
    top = pathlib.Path(git("rev-parse", "--show-toplevel").decode().rstrip("\n"))
    commit = git("rev-parse", "--verify", "--end-of-options", f"{base}^{{commit}}").decode().strip()
    # base のほうで進んだ分を、足した行に数えない
    start = git("merge-base", commit, "HEAD").decode().strip()
    diff = git(
        "-C", str(top), "-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "--no-textconv",
        "--no-relative", "--src-prefix=a/", "--dst-prefix=b/", "-U0", "-M", start, "--",
    )  # fmt: skip
    path, old, new, at = b"", 0, 0, 0
    for line in diff.split(b"\n"):
        # 中身の行を、頭の行と取り違えないよう、残りの行の数を数える
        if old and line.startswith(b"-"):
            old -= 1
        elif new and line.startswith(b"+"):
            yield top, name(path), at, line[1:]
            new, at = new - 1, at + 1
        elif m := HUNK.match(line):
            old, new = (int(m[k]) if m[k] is not None else 1 for k in (1, 3))
            at = int(m[2])
        elif line.startswith(b"+++ b/"):
            path = line[len(b"+++ b/") :]
        elif line.startswith(b'+++ "b/'):
            path = line[len(b'+++ "b/') : -1]
    # まだ git に足していないファイルは、全部が新しい行
    for f in git("-C", str(top), "ls-files", "-z", "--others", "--exclude-standard").split(b"\0"):
        if f and not (top / name(f)).is_symlink():
            try:
                body = (top / name(f)).read_bytes()
            except OSError as e:
                raise Unchecked(f"読めない: {name(f)}: {e}") from e
            if b"\0" not in body:
                yield from ((top, name(f), n, line) for n, line in enumerate(body.split(b"\n"), 1))


def name(path):
    return path.rstrip(b"\t").decode(errors="replace")


def text_of(line, where):
    try:
        return line.decode("utf-8")
    except UnicodeDecodeError as e:
        raise Unchecked(f"UTF-8 でないので読めない: {where}") from e


def main():
    p = argparse.ArgumentParser(description="使わないと決めた言葉が、新しく書いた文に無いかを見る")
    what = p.add_mutually_exclusive_group(required=True)
    what.add_argument("--base", metavar="ref", help="この ref から分かれたあとに足した行を見る")
    what.add_argument("--text", choices=["-"], help="標準入力の文を見る")
    p.add_argument("--table", type=pathlib.Path, default=TABLE, help="用語の表(既定は docs/terms.toml)")
    a = p.parse_args()

    terms = load(a.table)
    if a.text:
        lines = [(f"{n} 行目", raw) for n, raw in enumerate(sys.stdin.buffer.read().split(b"\n"), 1)]
    else:
        table = a.table.resolve()
        lines = [(f"{f}:{n}", raw) for top, f, n, raw in added(a.base) if (top / f).resolve() != table]
    bad = 0
    for where, raw in lines:
        for t in find(text_of(raw, where), terms):
            print(f"{where}: 「{t['avoid']}」は使わない。代わりの言葉: {t['instead']}")
            bad += 1
    if bad:
        print(f"terms.py: 使わない言葉が {bad} か所ある(用語の表: {a.table})", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Unchecked as e:
        print(f"terms.py: 確かめられない: {e}", file=sys.stderr)
        sys.exit(2)
