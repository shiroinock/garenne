#!/usr/bin/env bash
# リリースノートの本文を書き出す。あわせて、その元になる PR の本文を確かめる。
#
#   scripts/release-notes.sh write <前に公開したコミット。無ければ空> <このバージョンのコミット> <配布するファイルの名前>
#   scripts/release-notes.sh check       標準入力の PR の本文に、「## リリースノート」の項目が書いてあるかを確かめる(CI が使う)
#   scripts/release-notes.sh selftest    このスクリプト自身のテスト(CI が使う)
#
# 変更点は、main にマージした PR の本文の「## リリースノート」から取る。読むのは、このリリースをダウンロードして、自分の Mac で garenne を
# 使う開発者。項目の無い PR(この決まりより前のもの)は、タイトルを別の所に並べる。PR の本文を読むので、write には gh が要る。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
case "${1:-}:$#" in
  write:4 | check:1 | selftest:1) ;;
  *) echo "使い方: release-notes.sh write <前のコミット> <コミット> <ファイルの名前> | check | selftest" >&2; exit 2 ;;
esac
body=""
[ "$1" != check ] || body="$(cat)"

BODY="$body" python3 -I - "$root" "$@" <<'PY'
import json, os, re, subprocess, sys

REPO = "shiroinock/garenne"
HEADING = "リリースノート"
HOWTO = f"""PR の本文に「## {HEADING}」の項目を書く。読むのは、garenne をダウンロードして使う開発者。
- アプリや garenne コマンドの動作が変わるなら、変わることを1文で書く(いくつもあれば、箇条書きで1つずつ)
  例: 新しいバージョンに入れ替えるときに、前のバージョンを残すようになりました。
- 変わらないなら「なし」とだけ書く(テスト・CI・開発用の文書だけの変更など)"""
# 依存の更新を自動で出す bot。本文を書かないので、動作の変わらない変更とみなす
BOTS = {"renovate[bot]"}


def entry(body):
    """本文の「## リリースノート」に書いた文の一覧。「なし」なら空の一覧。項目が無いか、空なら None"""
    text = re.sub(r"<!--.*?-->", "", (body or "").replace("\r", ""), flags=re.S)
    found = re.search(rf"^##[ \t]+{HEADING}[ \t]*\n(.*?)(?=^#{{1,2}}[ \t]|\Z)", text + "\n", flags=re.S | re.M)
    if not found:
        return None
    # 書かれた最後の行のあとの、署名(🤖 …)は文でない
    lines = [l.strip() for l in found[1].splitlines() if l.strip() and not l.startswith("🤖")]
    if not lines:
        return None
    if len(lines) == 1 and re.fullmatch(r"(?:[-*][ \t]+)?(?:なし|無し)。?", lines[0]):
        return []
    notes = []
    for l in lines:
        item = re.match(r"[-*][ \t]+(.*)", l)
        # 箇条書きでない行は、前の文の続き
        if item or not notes:
            notes.append(item[1] if item else l)
        else:
            notes[-1] += l
    return notes


def plain(text):
    """PR の文を、ただの文字として出す。HTML・リンク・@ の通知は有効にしない。`コード` はそのまま"""
    out = []
    for i, part in enumerate(re.split(r"(`[^`\n]+`)", text)):
        if i % 2 == 0:
            part = re.sub(r"([\\`*_\[\]<>&#|~])", r"\\\1", part).replace("@", "@\u200b")
            part = re.sub(r"(?i)(://|www\.)", lambda u: u[0][0] + "\u200b" + u[0][1:], part)
        out.append(part)
    return "".join(out)


def changes(prs):
    """`prs`(番号・タイトル・本文・作った人)から、変更点の文を作る"""
    shown, same, old = [], [], []
    for number, title, body, author in prs:
        ref = f" (#{number})" if number else ""
        notes = [] if author in BOTS else entry(body)
        if notes:
            shown += [f"- {plain(n)}{ref}" for n in notes]
        else:
            (old if notes is None else same).append(f"- {plain(title)}{ref}")
    # 文の無い PR があるうちは、変わっていないと言い切らない
    nothing = "下の一覧の変更が入っています。" if old else "アプリと garenne コマンドの動作は、前のバージョンから変わっていません。"
    out = ["\n".join(shown) or nothing]
    for what, items in (("garenne の動作は変わらない変更(開発用。{}件)", same), ("リリースノートの文が書かれていない変更({}件。PR のタイトル)", old)):
        if items:
            out.append(f"<details><summary>{what.format(len(items))}</summary>\n\n" + "\n".join(items) + "\n\n</details>")
    return "\n\n".join(out)


def install(name, commit, since):
    build = name.split("-")[1]
    log = f"\n\n**Full Changelog**: https://github.com/{REPO}/compare/{since}...{commit}" if since else ""
    return f"""## 入れ方

Apple シリコンの Mac(macOS 26 以降)で動きます。`git` と `gh` が必要です。

```sh
gh release download build-{build} --repo {REPO} --pattern '{name}' &&
gh api 'repos/{REPO}/compare/main...{commit}' --jq .status | grep -qxE 'behind|identical' &&
gh attestation verify {name} --repo {REPO} \\
  --signer-workflow {REPO}/.github/workflows/release.yml --source-digest {commit} --deny-self-hosted-runners &&
tar -xzf {name}
```

2行目と3行目のコマンドは、ダウンロードしたファイルが、main のコミットから、このリポジトリの release.yml で作られたものかを確かめます。どちらかが失敗したら、ファイルを展開しないでください。

展開してできた `garenne-{build}` フォルダの中の `Garenne.app` を開きます。

- `Garenne.app` と、同じフォルダにある `core` フォルダは、一緒に置いてください。`Garenne.app` は、`core` の中のコマンドを使います。
- フォルダは、ホームフォルダの下(`~/Applications` など)に置いてください。`/Applications` に置くと、動いている前のバージョンから切り替わりません。
- 前のバージョンのフォルダは、そのバージョンで開いたシェルとセッションを全部終えるまで、消さないでください。中のファイルを使い続けています。

Apple の開発者の署名は、まだ付けていません。ブラウザでダウンロードすると、macOS がアプリを開くのを止めます。上のコマンドのように、`gh` でダウンロードしてください。

同梱しているライブラリのライセンスは、`core/share/garenne/third-party-licenses.txt` にあります。{log}"""


def write(root, since, commit, name):
    git = lambda *a: subprocess.run(["git", "-C", root, *a], check=True, capture_output=True, text=True).stdout
    print("## 変わったこと\n")
    if not since:
        print("最初のバージョンです。")
    else:
        subprocess.run(["git", "-C", root, "merge-base", "--is-ancestor", since, commit], check=True)
        prs = []
        for line in git("log", "--first-parent", "--format=%s%x00%b%x01", f"{since}..{commit}").split("\x01"):
            if not line.strip():
                continue
            subject, text = line.strip("\n").split("\0")
            m = re.match(r"Merge pull request #(\d+) ", subject)
            if not m:
                prs.append((None, subject, None, None))
                continue
            # 読めなければ、ここで失敗する(書いてある文を、書いていないことにしない)
            pr = json.loads(subprocess.run(["gh", "api", f"repos/{REPO}/pulls/{m[1]}"], check=True, capture_output=True, text=True).stdout)
            prs.append((m[1], pr["title"], pr["body"], pr["user"]["login"]))
        print(changes(prs))
    print("\n" + install(name, commit, since))


def selftest():
    same = lambda got, want: got == want or sys.exit(f"違う:\n{got!r}\n{want!r}")
    h = f"## {HEADING}\n"
    same(entry("本文だけ"), None)
    same(entry(None), None)
    same(entry(h), None)
    same(entry(h + "<!-- ここに書く -->\n\n## ほか\nあ"), None)
    same(entry(h + "なし"), [])
    same(entry("前\n\n" + h + "\n- なし。\n\n🤖 Generated with x"), [])
    same(entry(h + "\r\n1文です。\r\n"), ["1文です。"])
    same(entry(h + "- 1つめ。\n  続き。\n- 2つめ。\n\n### 細かいこと\n## ほか\n- 別"), ["1つめ。続き。", "2つめ。### 細かいこと"])
    same(entry(f"### {HEADING}\nあ"), None)
    same(plain("`a_b@c` を <img src=x> @me [a](b) https://x www.y"), "`a_b@c` を \\<img src=x\\> @\u200bme \\[a\\](b) https:\u200b// x w\u200bww.y".replace("// x", "//x"))
    got = changes([("3", "題3", h + "動作が変わりました。", "me"), ("2", "題2", h + "なし", "me"), ("1", "題1", "古い", "me"), ("4", "更新", "x", "renovate[bot]")])
    same(got.split("\n\n")[0], "- 動作が変わりました。 (#3)")
    same(("変わらない変更(開発用。2件)" in got, "書かれていない変更(1件" in got, "- 題1 (#1)" in got), (True, True, True))
    same(changes([("2", "題2", h + "なし", "me")]).startswith("アプリと garenne コマンドの動作は"), True)
    same(changes([("2", "題2", h + "なし", "me"), ("1", "題1", "古い", "me")]).startswith("下の一覧の変更"), True)
    print("ok")


mode, args = sys.argv[2], sys.argv[3:]
if mode == "write":
    write(sys.argv[1], *args)
elif mode == "selftest":
    selftest()
else:
    notes = entry(os.environ["BODY"])
    if notes is None:
        sys.exit(f"PR の本文に「## {HEADING}」の項目が無いか、空です。\n\n{HOWTO}")
    print("リリースノートに載る文:\n" + "\n".join(f"- {n}" for n in notes) if notes else "リリースノートには載らない(動作は変わらない変更)")
PY
