#!/bin/sh
# 過去の PR に振り分けを当て、result.md を書き直す(使い方は README.md)
#   sketch/triage/run.sh [いちばん新しい PR の番号(既定 207)] [本数(既定 60)]
set -eu
cd "$(dirname "$0")/../.."
# 部品の版は、根のものと同じにする
cp Cargo.lock sketch/triage/Cargo.lock
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}" exec cargo run --quiet --manifest-path sketch/triage/Cargo.toml -- "${1:-207}" "${2:-60}"
