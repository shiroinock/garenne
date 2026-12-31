#!/bin/bash
# GitHub で公開したリリースを、この Mac の使うアプリに入れる。
#
#   scripts/app-release.sh [版] [置く場所]    版は 20261231.81122 の形(既定は、いちばん新しい公開のもの)。置く場所の既定は ~/Applications/Garenne.app
#
# 落としたものが、main に入っている commit から、このリポジトリの release.yml で作られたことを確かめてから、広げる。どれかに落ちたら、
# 何も替えない。いまのアプリは残すので、`<データの置き場>/apps/back` で戻せる(scripts/app-swap.sh)。
#
# アプリは開き直さない。動いているアプリは、終わるまで前の版のまま動く。終えて(cmd+Q)開き直すと、サーバーも新しい版で立て直す。
# 動いているエージェントは、そのあいだも止まらない。
#
# 要るもの: gh(ログインしていること)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
repo=shiroinock/garenne
die() { echo "$*。何も替えていない" >&2; exit 1; }

[ $# -le 2 ] || { echo "使い方: app-release.sh [版] [置く場所]" >&2; exit 2; }
build="${1:-}"
dest="${2:-$HOME/Applications/Garenne.app}"
command -v gh > /dev/null || die "gh が無い"
if [ -z "$build" ]; then
  build="$(gh api "repos/$repo/releases/latest" --jq .tag_name)" || die "公開した版を調べられない"
  build="${build#build-}"
fi
[[ "$build" =~ ^[0-9]{8}\.[0-9]{1,6}$ ]] || die "版の形でない: $build"

work="$(mktemp -d "${TMPDIR:-/tmp}/garenne-release.XXXXXX")"
trap 'rm -rf "$work"' EXIT
# タグから引くと、下書きは見つからない
gh api "repos/$repo/releases/tags/build-$build" --jq .tag_name > /dev/null || die "公開されていない版: $build"
echo "落とす: $build"
gh release download "build-$build" --repo "$repo" --dir "$work" --pattern "garenne-$build-*-arm64.tar.gz" || die "落とせない: $build"
file="$(find "$work" -mindepth 1)"
[[ "$(basename "$file")" =~ ^garenne-$build-([0-9a-f]{8})-arm64\.tar\.gz$ ]] || die "思った名前のファイルでない: $file"
short="${BASH_REMATCH[1]}"
# タグの指す commit。注釈の付いたタグでも、commit まで解いた答えが返る
commit="$(gh api "repos/$repo/commits/build-$build" --jq .sha)" || die "版の commit を調べられない"
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] && [ "${commit:0:8}" = "$short" ] || die "ファイルの名前と、版の commit が違う: $short $commit"
state="$(gh api "repos/$repo/compare/main...$commit" --jq .status)" || die "main に入っているか、調べられない"
case "$state" in behind | identical) ;; *) die "main に入っていない commit の版($state): $commit" ;; esac
gh attestation verify "$file" --repo "$repo" --signer-workflow "$repo/.github/workflows/release.yml" \
  --source-digest "$commit" --deny-self-hosted-runners > /dev/null || die "このリポジトリの release.yml で作られたと確かめられない"
echo "確かめた: main の ${commit:0:7} から、GitHub で作られた"

mkdir "$work/x"
tar -C "$work/x" -xzf "$file"
[ "$(find "$work/x" -mindepth 1 -maxdepth 1)" = "$work/x/garenne-$build" ] || die "思った中身でない"
mkdir -p "$(dirname "$dest")"
"$root/scripts/app-swap.sh" install-release "$work/x/garenne-$build" "$dest"
echo "入れた: $dest(${build})。アプリを終えて(cmd+Q)開き直すと、この版になる"
