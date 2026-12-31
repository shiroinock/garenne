#!/usr/bin/env bash
# リリースに付ける文(変更点と入れ方)を書き出す。
#
#   scripts/release-notes.sh <前に公開した commit。無ければ空> <この版の commit> <配るファイルの名前>
#
# 変更点は、main に入った PR の題から作る。配るもの(アプリと本体)を変えたものを先に並べ、ほか(試験・CI・文書・iPhone)は畳む。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
[ $# = 3 ] || { echo "使い方: release-notes.sh <前に公開した commit> <この版の commit> <ファイルの名前>" >&2; exit 1; }

python3 -I - "$root" "$@" <<'PY'
import re, subprocess, sys
root, since, commit, name = sys.argv[1:]
git = lambda *a: subprocess.run(["git", "-C", root, *a], check=True, capture_output=True, text=True).stdout
# 使う人に届くもの。試験だけの変更は、届かない
SHIPS = re.compile(r"^(app/(Sources/(?!trialwatch/|Backstage/)|Icon/|Package\.)|crates/|mods/|Cargo\.|flake\.|scripts/(ghosttykit|app-bundle)\.sh$)")
TESTS = re.compile(r"(Test|Tests|SelfTest\w*)\.swift$|(^|/)tests?(/|\.rs$)")
shown, rest = [], []
if since:
    subprocess.run(["git", "-C", root, "merge-base", "--is-ancestor", since, commit], check=True)
    for line in git("log", "--first-parent", "--format=%H%x00%P%x00%s%x00%b%x01", f"{since}..{commit}").split("\x01"):
        if not line.strip():
            continue
        h, parents, subject, body = line.strip("\n").split("\0")
        m = re.match(r"Merge pull request #(\d+) ", subject)
        title = (body.strip().splitlines() or [subject])[0] if m else subject
        # 題は、そのままの字で出す(HTML・Markdown・@ の呼びかけ・リンクとして効かせない)
        title = re.sub(r"([\\`*_\[\]<>&#|~])", r"\\\1", title).replace("@", "@\u200b")
        title = re.sub(r"(?i)(://|www\.)", lambda u: u[0][0] + "\u200b" + u[0][1:], title)
        files = git("diff", "--name-only", f"{h}^1", h).splitlines()
        ships = any(SHIPS.search(f) and not TESTS.search(f) for f in files)
        (shown if ships else rest).append(f"- {title}" + (f" (#{m[1]})" if m else ""))
print("## 変わったこと\n")
if not since:
    print("はじめての版。")
else:
    print("\n".join(shown) or "アプリと本体は、前の版から変わっていない。")
    if rest:
        print(f"\n<details><summary>使う人には見えない変更({len(rest)} 件)</summary>\n\n" + "\n".join(rest) + "\n\n</details>")
print(f"""
## 入れ方

Apple シリコンの Mac(macOS 26 から)だけで動く。`git` と `gh` が要る。

```sh
gh release download build-{name.split('-')[1]} --repo shiroinock/garenne --pattern '{name}' &&
gh api 'repos/shiroinock/garenne/compare/main...{commit}' --jq .status | grep -qxE 'behind|identical' &&
gh attestation verify {name} --repo shiroinock/garenne \\
  --signer-workflow shiroinock/garenne/.github/workflows/release.yml --source-digest {commit} --deny-self-hosted-runners &&
tar -xzf {name}
```

2行めと3行めは、この版が、main に入っている commit から、このリポジトリの release.yml で作られたことを確かめる。通らなければ、広げない。
できた `garenne-{name.split('-')[1]}` フォルダの `Garenne.app` を開く。同じフォルダの `core` と離さない。置き場所はホームの下(`~/Applications` など)にする(`/Applications` では、動いている前の版の本体から切り替わらない)。前の版のフォルダは、その版で開いたシェルとセッションが全部終わるまで消さない(中のファイルを使い続けている)。

Apple の開発者の署名はまだ付いていない。ブラウザで落とすと、macOS が開くのを止めるので、上のように `gh` で落とす。

使っている部品のライセンスは、`core/share/garenne/third-party-licenses.txt` にある。""")
PY
