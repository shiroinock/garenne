#!/usr/bin/env bash
# CI の Nix のキャッシュに署名する鍵を作り、GitHub に登録する。**人が流す**(リポジトリの管理者の gh を使う)。
# 秘密鍵は、画面にもファイルにも出さず、GitHub の environment「nix-cache」(main だけが使える)に直に入れる。
# 公開鍵は .github/nix-cache.pub に書くので、コミットする。流し直すと、鍵を取り替える
set -euo pipefail
cd "$(dirname "$0")/.."
repo="$(gh repo view --json nameWithOwner --jq .nameWithOwner)"

# main だけが使える environment を用意してから、鍵を入れる
gh api -X PUT "repos/$repo/environments/nix-cache" --input - > /dev/null <<'J'
{ "deployment_branch_policy": { "protected_branches": false, "custom_branch_policies": true } }
J
rules() { gh api "repos/$repo/environments/nix-cache/deployment-branch-policies" --jq '[.branch_policies[] | .type + ":" + .name] | join(" ")'; }
[ -n "$(rules)" ] || gh api -X POST "repos/$repo/environments/nix-cache/deployment-branch-policies" -f name=main -f type=branch > /dev/null
[ "$(rules)" = "branch:main" ] || { echo "nix-cache を使えるブランチが main だけになっていない: $(rules)" >&2; exit 1; }

secret="$(nix key generate-secret --key-name "garenne-ci-$(date +%Y%m%d)")"
printf %s "$secret" | gh secret set NIX_CACHE_SECRET_KEY --env nix-cache --repo "$repo"
printf %s "$secret" | nix key convert-secret-to-public > .github/nix-cache.pub
echo >> .github/nix-cache.pub
echo "登録した。.github/nix-cache.pub をコミットする: $(cat .github/nix-cache.pub)"
