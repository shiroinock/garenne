#!/usr/bin/env bash
# GitHub で組み立てて配るリリースを作る(.github/workflows/release.yml)。
#
#   scripts/release.sh build <フォルダ>   画面と本体を組み立て、中を調べてから、1つのファイルとその説明(release.json)を置く
#   scripts/release.sh inspect <フォルダ> 配るものの中に、手元のパスとシークレットの形が無いか、部品のライセンスの一覧があるかを見る
#
# 配るファイルの中身:Garenne.app と core(本体。bin・lib・share)。Nix の無い Mac でも動く。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
die() { echo "release.sh: $*" >&2; exit 1; }

build() {
  local out="$1" work store version id commit bin name share
  [ -z "$(git -C "$root" status --porcelain)" ] || die "コミットしていない変更がある"
  # ヘッダーだけの、組み立てて動かないものでないか
  [ -d "$root/app/Frameworks/GhosttyKit.xcframework" ] || die "GhosttyKit が無い。先に scripts/ghosttykit.sh を流す"
  share="$(sed -n 's/^GHOSTTY_TAG="\(.*\)"$/\1/p' "$root/scripts/ghosttykit.sh")"
  share="${XDG_DATA_HOME:-$HOME/.local/share}/garenne/ghostty/$share/share"
  [ -d "$share/ghostty/themes" ] || die "Ghostty のテーマなどが無い: $share"
  mkdir -p "$out"
  [ -z "$(ls -A "$out")" ] || die "空のフォルダを渡す: $out"
  store="$(cd "$root" && nix build .#garenne-portable --no-link --print-build-logs --print-out-paths)"
  version="$(cat "$store/share/garenne/version")"
  id="$(cat "$store/share/garenne/build")"
  # 版ごとに別のフォルダになるようにする。同じ場所に広げると、動いている前の本体と見分けられない
  work="$(mktemp -d)/garenne-$id"
  mkdir "$work"
  cp -R "$store" "$work/core"
  chmod -R u+w "$work/core"
  commit="$(git -C "$root" rev-parse HEAD)"
  case "$version" in *"(${commit:0:7}"*) ;; *) die "版が commit と合わない: $version $commit" ;; esac
  (cd "$root/app" && swift build -c release)
  bin="$(cd "$root/app" && swift build -c release --show-bin-path)/Garenne"
  "$root/scripts/app-bundle.sh" "$bin" "$work/Garenne.app" "$version" "$id" \
    --licenses "$store/share/garenne/third-party-licenses.txt" --links --ghostty "$share"
  own_core "$work"
  inspect "$work"
  name="garenne-$id-${commit:0:8}-arm64.tar.gz"
  # 人の名前と、拡張属性を入れない
  COPYFILE_DISABLE=1 tar -C "$(dirname "$work")" --uid 0 --gid 0 --uname '' --gname '' --no-xattrs -czf "$out/$name" "garenne-$id"
  python3 -I - "$out" "$name" "$commit" "$version" "$id" <<'PY'
import hashlib, json, os, sys
out, name, commit, version, build = sys.argv[1:]
data = open(os.path.join(out, name), "rb").read()
info = {"v": 1, "commit": commit, "version": version, "build": build, "file": name,
        "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}
open(os.path.join(out, "release.json"), "w").write(json.dumps(info, ensure_ascii=False, indent=2) + "\n")
print(json.dumps(info, ensure_ascii=False))
PY
}

# 配った形のアプリが、PATH に garenne が無くても、隣の本体を選ぶか。画面は出さない
own_core() {
  local app="$1/Garenne.app/Contents/MacOS/Garenne" name got
  # この口の無い版を動かすと、ふつうに画面が立つ
  grep -aqF -- '--print-program-path' "$app" || die "アプリに --print-program-path が無い"
  for name in garenne garenne-pty; do
    got="$(env -i HOME="$(mktemp -d)" PATH=/usr/bin:/bin "$app" --print-program-path "$name")"
    [ -n "$got" ] && [ "$got" -ef "$1/core/bin/$name" ] || die "アプリが隣の $name を選ばない: ${got:-見つからない}"
  done
  # ~/Applications などに入れた形:隣に core が無く、版のフォルダにある(scripts/app-swap.sh の install-release と同じ置き方)
  local home key
  home="$(mktemp -d)"
  key="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$1/Garenne.app/Contents/Info.plist")-$(cat "$1/Garenne.app/Contents/Info.plist" "$app" | shasum -a 256 | cut -c1-6)"
  mkdir -p "$home/Applications" "$home/.local/share/garenne/apps/$key"
  cp -R "$1/Garenne.app" "$home/Applications/Garenne.app"
  cp -R "$1/core" "$home/.local/share/garenne/apps/$key/core"
  for name in garenne garenne-pty; do
    got="$(env -i HOME="$home" PATH=/usr/bin:/bin "$home/Applications/Garenne.app/Contents/MacOS/Garenne" --print-program-path "$name")"
    [ -n "$got" ] && [ "$got" -ef "$home/.local/share/garenne/apps/$key/core/bin/$name" ] || die "入れた形のアプリが、版のフォルダの $name を選ばない: ${got:-見つからない}"
  done
  rm -rf "$home"
  echo "アプリは、隣の core の本体を選ぶ。入れた形では、版のフォルダの本体を選ぶ"
}

inspect() {
  python3 -I - "$1" <<'PY'
import os, re, sys
# 公開されるので、人の Mac のパス(GitHub の Mac のものは、組み立てた場所として残る)と、シークレットの形が、1つも無いこと。見つけたものは、そのままは出さない
BAD = {
    "人のフォルダのパス": rb"/Users/(?!runner/)[A-Za-z0-9._-]+/",
    "一時のフォルダのパス": rb"/private/(?:tmp|var/folders)/[A-Za-z0-9._-]{2,}/",
    "GitHub のトークン": rb"gh[pousr]_(?:[A-Za-z0-9]{36}|[0-9]+_eyJ[A-Za-z0-9_-]{20})|github_pat_[A-Za-z0-9_]{60}",
    # 続けて置かれた指定の名前(--ask-for-…)と見分けるため、大文字と数字のどちらもあるものだけ
    "Anthropic・OpenAI の鍵": rb"(?<![A-Za-z0-9])sk-(?=[A-Za-z_-]{0,39}[0-9])(?=[a-z0-9_-]{0,39}[A-Z])[A-Za-z0-9_-]{40}",
    "AWS の鍵": rb"AKIA[0-9A-Z]{16}",
    "1Password のトークン": rb"ops_eyJ[A-Za-z0-9_-]{40}",
    "秘密鍵": rb"-----BEGIN [A-Z ]*PRIVATE KEY-----\s+[A-Za-z0-9+/=]{40}",
}
# 配らないと決めたもの。ライセンスの一覧には、選べる条件の1つとして GPL の文が出てよい
KEEP_OUT = {
    "GPL のファイル": rb"GNU (?:Lesser )?General Public License",
    "libintl(LGPL)": rb"libintl|bindtextdomain|d?c?gettext\x00",
}
LISTS = {"third-party-licenses.txt"}
bad = files = 0
for d, dirs, names in os.walk(sys.argv[1]):
    # フォルダを指すリンクは、フォルダのほうに入る
    for n in names + [x for x in dirs if os.path.islink(os.path.join(d, x))]:
        p = os.path.join(d, n)
        if os.path.islink(p):
            to = os.readlink(p)
            if os.path.isabs(to):
                print(f"BAD {os.path.relpath(p, sys.argv[1])}: 絶対パスへのリンク"); bad += 1
            continue
        files += 1
        data = open(p, "rb").read()
        if "shell-integration" in os.path.relpath(p, sys.argv[1]).split(os.sep):
            print(f"BAD {os.path.relpath(p, sys.argv[1])}: Ghostty のシェルの統合は配らない"); bad += 1
        for what, pattern in (BAD if n in LISTS else BAD | KEEP_OUT).items():
            hits = [m.start() for m in re.finditer(pattern, data)]
            if hits:
                print(f"BAD {os.path.relpath(p, sys.argv[1])}: {what} {len(hits)} か所(はじめは {hits[0]} バイト目)"); bad += 1
# 部品のライセンスの一覧が、アプリと本体のどちらにもあり、空でないこと
for name in ("Garenne.app/Contents/Resources/third-party-licenses.txt", "core/share/garenne/third-party-licenses.txt"):
    p = os.path.join(sys.argv[1], name)
    if not os.path.isfile(p) or not open(p, "rb").read().strip():
        print(f"BAD {name}: 部品のライセンスの一覧が無いか、空"); bad += 1
print(f"調べたファイル {files}、見つけたもの {bad}")
sys.exit(1 if bad or not files else 0)
PY
}

case "${1:-}" in
  build | inspect) [ $# = 2 ] || die "$1 には、1つだけ渡す"; "$@" ;;
  *) die "使い方: release.sh build <フォルダ> | inspect <フォルダ>" ;;
esac
