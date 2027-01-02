#!/usr/bin/env bash
# 設計のモデルの検査(checks.spec)を、この PR で動かすかを、GITHUB_OUTPUT の形で出す(.github/workflows/ci.yml から呼ぶ)
#   ci-spec-changed.sh <system> <比べる commit>
# 検査の結果は、モデル・スクリプト・ツールの版だけで決まる(種を固定している)。その全部が入る drv が <比べる commit> と同じなら、
# 結果も同じなので動かさない。比べられなければ、動かす
set -uo pipefail
cd "$(dirname "$0")/.."
drv() { nix eval --raw "$1#checks.$2.spec.drvPath"; }
base="$(mktemp -d)"
trap 'git worktree remove --force "$base/src" >/dev/null 2>&1; rm -rf "$base"' EXIT
run=true
if git worktree add --detach "$base/src" "$2" >&2 && was="$(drv "$base/src" "$1")" && now="$(drv . "$1")"; then
  echo "前: $was" >&2
  echo "後: $now" >&2
  if [ -n "$now" ] && [ "$was" = "$now" ]; then run=false; fi
fi
echo "run=$run"
