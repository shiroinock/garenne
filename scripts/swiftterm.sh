#!/usr/bin/env bash
# iPhone のアプリでターミナルを描く部品(SwiftTerm、MIT)のソースを、固定したコミットから取り、ios/Terminal/SwiftTerm に置く。
# もう置いてあれば、中身が同じかだけを確かめる。scripts/ios.sh が、組み立てる前に流す。
#
# パッケージとして取らないのは、組み立てのたびに動く道具(build plugin)と、使わない依存が付いてくるため。要るソースだけを、
# ios/Terminal/Package.swift で組み立てる。道具が書き出すはずの2つのファイルは、ios/Terminal/Generated に手で書いてある。
#
# 版を上げるとき:COMMIT を替え、SUM を空にして流すと、新しいハッシュを出して止まる。Generated の2つも見直す
set -euo pipefail

COMMIT="2ac12e98beadedc67cd56e622285a38f369075b8" # v1.99.6
SUM="8fa2a28161a067bc9e42fc22fa148f06deeee6263614d31e760b8066b0991034"

root="$(cd "$(dirname "$0")/.." && pwd)"
dest="$root/ios/Terminal/SwiftTerm"
die() { echo "swiftterm.sh: $*" >&2; exit 1; }

# 置いたものの、名前と中身を全部まとめたハッシュ
sum() { (cd "$1" && find . -type f | LC_ALL=C sort | tr '\n' '\0' | xargs -0 /usr/bin/shasum -a 256 | /usr/bin/shasum -a 256 | cut -d' ' -f1); }

if [ -d "$dest" ]; then
  have="$(sum "$dest")"
  [ "$have" = "$SUM" ] && exit 0
  echo "版が替わったか、中身が変わっているので、取り直す: $dest" >&2
fi

mkdir -p "$(dirname "$dest")"
tmp="$(mktemp -d "$(dirname "$dest")/.swiftterm.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# 人の git の設定は使わず、このリポジトリの設定にも書かない
g() { GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 git -C "$tmp/git" "$@"; }
mkdir "$tmp/git"
g init -q
g fetch -q --depth 1 https://github.com/migueldeicaza/SwiftTerm.git "$COMMIT" || die "取れない(ネットを確かめる)"
[ "$(g rev-parse FETCH_HEAD)" = "$COMMIT" ] || die "コミットが違う"
mkdir "$tmp/new"
g archive FETCH_HEAD LICENSE Sources/SwiftTerm | tar -x -C "$tmp/new"
have="$(sum "$tmp/new")"
[ "$have" = "$SUM" ] || die "ハッシュが合わない(期待 ${SUM:-無し}、実際 $have)"
rm -rf "$dest"
mv "$tmp/new" "$dest"
echo "置いた: $dest"
