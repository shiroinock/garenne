"""配るものに使っている部品の、著作権の表示とライセンスの本文を、1つのファイルにまとめる(flake.nix の garenne-notices)。

  notices.py <Rust の部品のフォルダ> <Ghostty の部品のフォルダ> <Ghostty のソース> <手で置いた本文のフォルダ>

組み立てにだけ使う部品も入る(多いほうに倒す)。本文の無い部品があれば落ちる。
"""

import os
import re
import sys

TEXT = re.compile(r"(?i)^(un)?licen[sc]e|^copying|^notice|^copyright|^ofl")
# macOS の配るものには入らないので、本文が無くてよいもの(名前の頭)
ELSEWHERE = ("r-efi-", "winapi-i686-", "winapi-x86_64-", "windows", "gobject-")
# 本文が部品の中に無いので、元のリポジトリから取って置いたもの(中にあるファイル → 本文)
BY_HAND = {"dcimgui.h": "dear_bindings.txt", "3024 Day": "iTerm2-Color-Schemes.txt"}


def texts(d, depth):
    """`d` の中の、ライセンスのファイル(`depth` 段まで)"""
    found = []
    for at, dirs, files in os.walk(d, followlinks=False):
        dirs.sort()
        if at[len(d) :].count(os.sep) >= depth:
            dirs.clear()
        found += [os.path.join(at, f) for f in sorted(files) if TEXT.match(f) and not f.endswith((".rs", ".zig", ".c", ".h", ".py"))]
    return found


def main(crates, zig, ghostty, hand):
    parts, missing = [("Ghostty", ghostty, 0)], []
    for root in (crates, zig):
        for at, dirs, files in os.walk(root, followlinks=True):
            dirs.sort()
            # Rust の部品は Cargo.toml のあるフォルダ、Ghostty の部品は置き場のすぐ下
            if root == zig and at != root or root == crates and "Cargo.toml" in files:
                parts.append((os.path.basename(at), os.path.realpath(at), 3 if root == zig else 1))
                dirs.clear()
    seen = {}
    for name, d, depth in parts:
        found = texts(d, depth)
        if not found:
            found = [os.path.join(hand, t) for mark, t in BY_HAND.items() if os.path.exists(os.path.join(d, mark))]
        if not found and not name.startswith(ELSEWHERE):
            missing.append(name)
        for f in found:
            body = open(f, encoding="utf-8", errors="replace").read().strip()
            names = seen.setdefault(body, [])
            if name not in names:
                names.append(name)
    if missing or len(parts) < 50:
        sys.exit(f"ライセンスの本文が見つからない部品: {missing}(部品 {len(parts)})。本文を scripts/notices に置くか、配るものに入らないなら ELSEWHERE に足す")
    print("garenne is distributed with the software listed below.\n")
    for body, names in seen.items():
        print("=" * 78 + "\n" + "\n".join(names) + "\n" + "-" * 78 + f"\n{body}\n")
    print(f"部品 {len(parts)}、本文 {len(seen)}", file=sys.stderr)


main(*sys.argv[1:])
