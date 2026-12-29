#!/usr/bin/env bash
# CI の Nix のキャッシュ(.github/workflows/ci.yml と cache.yml から呼ぶ)
#   ci-cache.sh key <system>    キャッシュの key を、GITHUB_OUTPUT の形で出す
#   ci-cache.sh sign <フォルダ>  ./result(ci-deps)の部品を、署名してフォルダに書く。鍵は NIX_CACHE_SECRET_KEY
#   ci-cache.sh args <フォルダ>  そのフォルダから読むときに nix に渡す引数を、1行に1つ出す
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1:-}" in
key)
  # 部品の drv のハッシュ(組み立て方が変われば変わる)と、固定した版(flake.lock・Cargo.lock)と署名の鍵のハッシュ。どれか1つでも
  # 変われば、別の key になる。鍵も入れるのは、取り替えたあとに、前の鍵で署名したものが残って使われないままにならないように
  drv="$(nix eval --raw .#ci-deps.drvPath)"
  drv="${drv##*/}"
  files=(flake.lock Cargo.lock)
  [ ! -f .github/nix-cache.pub ] || files+=(.github/nix-cache.pub)
  pins="$(git hash-object "${files[@]}" | git hash-object --stdin)"
  echo "key=garenne-nix-v1-$2-${drv%%-*}-${pins:0:16}"
  ;;
sign)
  dir="$2"
  [ -n "${NIX_CACHE_SECRET_KEY:-}" ] || { echo "署名の鍵が無い(environment nix-cache の NIX_CACHE_SECRET_KEY)" >&2; exit 1; }
  umask 077
  key="$(mktemp)"
  trap 'rm -f "$key"' EXIT
  printf %s "$NIX_CACHE_SECRET_KEY" > "$key"
  unset NIX_CACHE_SECRET_KEY
  # 読む側の Nix(root)も読めるように、置き場はふつうの権限で作る
  (umask 022 && mkdir "$dir" && grep '^/nix/store/' ./result | xargs nix copy --to "file://$dir?compression=zstd&secret-key=$key")
  # 公式のキャッシュにあるものは、そちらから取れるので入れない
  for f in "$dir"/*.narinfo; do
    ! grep -q '^Sig: cache.nixos.org-1:' "$f" || rm -f "$dir/$(sed -n 's/^URL: //p' "$f")" "$f"
  done
  echo "入れたもの: $(find "$dir" -name '*.narinfo' | wc -l) 個、$(du -sh "$dir" | cut -f1)"
  ;;
args)
  # 署名の違うもの・壊れたものは使わず、組み立てる(--fallback)
  printf '%s\n' --extra-substituters "file://$2" --extra-trusted-public-keys "$(cat .github/nix-cache.pub)" --fallback
  ;;
*)
  echo "使い方: ci-cache.sh key <system> | sign <フォルダ> | args <フォルダ>" >&2
  exit 1
  ;;
esac
