#!/usr/bin/env bash
# CI の Nix のキャッシュに署名する鍵を作り、GitHub に登録する。**人が流す**(リポジトリの管理者のログインが要る)。
#   scripts/ci-cache-key.sh                   ふつうの gh で流す
#   GH=gh-upstream scripts/ci-cache-key.sh    別の gh で流す(ふだんの gh の権限を絞っているとき)
# 秘密鍵は、画面にもファイルにも出さず、GitHub の environment「nix-cache」(main だけが使える)に直に入れる。
# 公開鍵は、登録が通ってから .github/nix-cache.pub に書くので、コミットする。流し直すと、鍵を取り替える
set -euo pipefail
cd "$(dirname "$0")/.."
gh="${GH:-gh}"
pub=.github/nix-cache.pub
die() { echo "ci-cache-key.sh: $*" >&2; exit 1; }

command -v "$gh" > /dev/null || die "$gh が見つからない"
repo="$("$gh" repo view --json nameWithOwner --jq .nameWithOwner)" || die "$gh でリポジトリを読めない。何も作っていない"
env="repos/$repo/environments/nix-cache"
# 何かを作る前に、secret を扱える権限があるかを見る(environment の一覧は、権限を絞った gh でも読めるので、見分けに使えない)
"$gh" api "repos/$repo/actions/secrets/public-key" > /dev/null 2>&1 ||
  die "$gh には、$repo の secret を扱う権限が無い。何も作っていない。自分のログインの gh で流し直す(例:GH=gh-upstream scripts/ci-cache-key.sh)"

# main だけが使える environment を用意してから、鍵を入れる
"$gh" api -X PUT "$env" --input - > /dev/null <<'J' || die "environment を作れない。鍵は登録していない"
{ "deployment_branch_policy": { "protected_branches": false, "custom_branch_policies": true } }
J
rules() { "$gh" api "$env/deployment-branch-policies" --jq '[.branch_policies[] | .type + ":" + .name] | join(" ")'; }
now="$(rules)" || die "nix-cache を使えるブランチを読めない。鍵は登録していない"
if [ -z "$now" ]; then
  "$gh" api -X POST "$env/deployment-branch-policies" -f name=main -f type=branch > /dev/null || die "nix-cache を main だけに絞れない。鍵は登録していない"
  now="$(rules)" || die "nix-cache を使えるブランチを読めない。鍵は登録していない"
fi
[ "$now" = "branch:main" ] || die "nix-cache を使えるのが main だけになっていない($now)。鍵は登録していない。GitHub の Settings → Environments → nix-cache で main だけにしてから流し直す"

secret="$(nix key generate-secret --key-name "garenne-ci-$(date +%Y%m%d)")"
# 公開鍵を先に用意し、登録が通ってから書く(片方だけが新しくならないように)
printf %s "$secret" | nix key convert-secret-to-public > "$pub.new"
trap 'rm -f "$pub.new"' EXIT
echo >> "$pub.new"
printf %s "$secret" | "$gh" secret set NIX_CACHE_SECRET_KEY --env nix-cache --repo "$repo" || die "鍵を登録できない。$pub は変えていない"
mv "$pub.new" "$pub"
echo "登録した。$pub をコミットする: $(cat "$pub")"
