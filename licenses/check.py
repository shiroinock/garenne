"""ライセンスの一覧に抜けが無いかを見る(licenses/default.nix の check)。

  check.py <一覧> <Rust の部品> <標準ライブラリの部品> <ghostty.nix> <Ghostty のコミット>

部品のファイルは、1行に「名前 版」。Ghostty の部品の名前は、ghostty.nix の part の行から取る。
"""

import re
import sys

LINE = "=" * 80
# 標準ライブラリのうち、配るものに入らないもの:まとめるだけの sysroot、マクロを組み立てるときの proc_macro、試験の test
NOT_LINKED = {"sysroot 0.0.0", "proc_macro 0.0.0", "test 0.0.0"}


def problems(text, rust, std, ghostty, rev):
    """一覧 `text` に足りないもの"""
    parts = re.split(r"^######## \d\. .*########$", text, flags=re.M)
    if len(parts) != 4:
        return [f"節が3つでない: {len(parts) - 1}"]
    bad = []
    for name, part, want in (("Rust の部品", parts[1], rust), ("標準ライブラリ", parts[2], std)):
        # 「ライセンスの名前:」の下に、2字下げで部品が並び、空の行のあとに文が続く
        have = set()
        for block in part.split(LINE)[1:]:
            head, _, body = block.strip("\n").partition("\n\n")
            listed = re.findall(r"^  (\S+ \d\S*)", head, flags=re.M)
            if listed and len(body.strip()) < 100:
                bad.append(f"{name}: 文が無い: {listed}")
            else:
                have.update(listed)
        bad += [f"{name}: 一覧に無い: {w}" for w in sorted(set(want) - have)]
    have = {}
    # 見出しは、線・名前・「  アプリ…」の3行。同じ線が、文の中にもある
    for block in re.split(rf"\n{LINE}\n(?=[^\n]+\n  アプリ)", parts[3])[1:]:
        name, _, rest = block.partition("\n")
        # 名前の下の1行(どこに入るか)を除いた残りが、文
        have[name] = rest.partition("\n")[2].strip()
    bad += [f"Ghostty: 一覧に無い: {w}" for w in ghostty if w not in have]
    bad += [f"Ghostty: 表に無い: {n}" for n in have if n not in ghostty]
    bad += [f"Ghostty: 文が無い: {n}" for n, body in have.items() if len(body) < 100]
    if f"Ghostty のコミット:{rev}\n" not in parts[3]:
        bad.append(f"licenses/ghostty.txt が、いまの Ghostty({rev})のものでない。作り直す(licenses/ghostty.nix)")
    return bad


def drop(text, name):
    """`name` の部品を1つ抜いた一覧"""
    out = re.sub(rf"^  {re.escape(name)}(?= |$).*\n", "", text, flags=re.M)
    return out if out != text else text.replace(f"{LINE}\n{name}\n", f"{LINE}\n別のもの\n")


def main(text, rust, std, nix, rev):
    text = open(text).read()
    rust, std = ([x for x in open(f).read().splitlines() if x and x not in NOT_LINKED] for f in (rust, std))
    ghostty = [a or b for a, b in re.findall(r'^\s*part (?:"([^"]+)"|(\S+)) "', open(nix).read(), flags=re.M)]
    if min(len(rust), len(std), len(ghostty)) < 5:
        sys.exit(f"部品を数えられなかった: {len(rust)} {len(std)} {len(ghostty)}")
    if bad := problems(text, rust, std, ghostty, rev):
        sys.exit("\n".join(bad))
    for name in (rust[0], std[0], ghostty[0], ghostty[-1]):
        if not any(name in b for b in problems(drop(text, name), rust, std, ghostty, rev)):
            sys.exit(f"抜いても気付かない: {name}")
    # 文だけを抜く
    last = text.rindex(f"\n{LINE}\n")
    if not problems("\n".join(text[last + 1 :].split("\n")[:3]).join([text[: last + 1], "\n"]), rust, std, ghostty, rev):
        sys.exit("文が無くても気付かない")
    print(f"Rust の部品 {len(rust)}、標準ライブラリ {len(std)}、Ghostty {len(ghostty)} が、全部、一覧にある")


main(*sys.argv[1:])
