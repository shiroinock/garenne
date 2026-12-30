#!/usr/bin/env bash
# 守りのコードに、わざと間違いを入れて、試験が気付くかを測る(.github/workflows/mutants.yml から呼ぶ。cargo-mutants は
# `nix develop .#mutants` に入っている)
#   mutants.sh run <base> <フォルダ> <いつまで(UNIX の秒)>  <base> から変えた行の分だけ測り、フォルダに書く
#   mutants.sh summary <フォルダ>                            測れたところまでを、Markdown で出す
# 見逃しがあっても、時間が足りなくても、0 で終わる(見せるだけで、止めない)
set -euo pipefail
cd "$(dirname "$0")/.."

# 変えるときは、.github/workflows/mutants.yml の paths も
FILES=(
  crates/garenne/src/access.rs
  crates/garenne/src/gate.rs
  crates/garenne/src/permit.rs
  crates/garenne/src/recall.rs
)

# GitHub の PR の画面に出す注記
note() { [ -z "${GITHUB_ACTIONS:-}" ] || echo "::$1 title=守りの試験::$2" >&2; }

lines() { if [ -f "$1" ]; then wc -l < "$1" | tr -d ' '; else echo 0; fi; }

case "${1:-}" in
run)
  base="$2" dir="$3" until="$4"
  mkdir -p "$dir"
  git diff "$base" HEAD -- "${FILES[@]}" > "$dir/diff"
  left=$((until - $(date +%s)))
  if [ "$left" -lt 1 ]; then
    echo 124 > "$dir/code"
    exit 0
  fi
  files=()
  for f in "${FILES[@]}"; do files+=(--file "$f"); done
  code=0
  # 差分の組み立てを速くする(バックトレースの行番号は要らない)
  export CARGO_PROFILE_DEV_DEBUG=false CARGO_INCREMENTAL=1
  # 先に1度組み立てて、並べる置き場のそれぞれに写す(外の部品を、置き場の数だけ組み立て直さないように)
  timeout --signal INT --kill-after 10 "$left" cargo test --package garenne --lib --no-run || code=$?
  left=$((until - $(date +%s)))
  # `--lib` は --cargo-arg で渡す(--cargo-test-arg では組み立てに効かず、tests/core まで毎回組み立てる)。
  # 並べるのは、1つに 2GB ほど見て 4 つ(GitHub の Linux は 4 コア・16GB)。時間で切り上げても、いつも同じ所が残らないように混ぜる
  if [ "$code" = 0 ] && [ "$left" -gt 0 ]; then
    timeout --signal INT --kill-after 10 "$left" \
      cargo mutants --in-diff "$dir/diff" --output "$dir" --package garenne "${files[@]}" --cargo-arg=--lib \
      --jobs 4 --copy-target true --shuffle --caught --annotations none --colors never || code=$?
  elif [ "$code" = 0 ]; then
    code=124
  elif [ "$code" != 124 ] && [ "$code" != 137 ]; then
    code=4
  fi
  # かかった長さ(秒)を、記録に出す
  [ ! -s "$dir/mutants.out/outcomes.json" ] || jq --raw-output '
    .outcomes[] | "\(.summary)\t\([.phase_results[] | "\(.phase) \(.duration | round)"] | join(" "))\t\(.scenario | if type == "string" then . else .Mutant.name end)"
  ' "$dir/mutants.out/outcomes.json" || true
  echo "$code" > "$dir/code"
  ;;
summary)
  dir="$2" out="$2/mutants.out"
  code="$(cat "$dir/code" 2> /dev/null || echo なし)"
  all=0
  [ ! -s "$out/mutants.json" ] || all="$(jq length "$out/mutants.json")"
  caught="$(lines "$out/caught.txt")" missed="$(lines "$out/missed.txt")"
  slow="$(lines "$out/timeout.txt")" broken="$(lines "$out/unviable.txt")"
  rest=$((all - caught - missed - slow - broken))
  echo "## 守りの試験が、間違いに気付くか"
  echo
  case "$code" in
  0 | 2 | 3 | 124 | 137) ;;
  *)
    why="終わり方 $code"
    [ "$code" != 4 ] || why="間違いを入れる前から、試験が落ちるか、組み立たない"
    echo "**測れなかった**($why)。くわしくは、この実行の記録を見る。"
    note warning "測れなかった($why)"
    exit 0
    ;;
  esac
  case "$code" in 124 | 137) late=1 ;; *) late= ;; esac
  if [ "$all" = 0 ]; then
    if [ -n "$late" ]; then
      echo "**時間が足りず、1つも測れなかった。**"
      note warning "時間が足りず、1つも測れなかった"
    else
      echo "変えた行に、入れられる間違いは無かった。"
    fi
    exit 0
  fi
  [ -z "$late" ] || { echo "**15 分で終わらなかったので、途中までの数。**"; echo; }
  echo "変えた行に、わざと間違いを1つずつ入れて、本体を立てない試験(\`cargo test -p garenne --lib\`)が落ちるかを見た。"
  echo
  echo "| 入れる間違い | 気付いた | 見逃した | 終わらなくなった | 組み立たない | まだ測っていない |"
  echo "|---|---|---|---|---|---|"
  echo "| $all | $caught | $missed | $slow | $broken | $rest |"
  if [ "$missed" != 0 ]; then
    echo
    echo "### 見逃した間違い"
    echo
    echo "| 場所 | 入れた間違い |"
    echo "|---|---|"
    # 1行は「場所:行:桁: 間違い」。間違いにはコードが入るので、表や印が崩れないように逃がす
    jq --raw-input --raw-output --arg at "${GITHUB_SERVER_URL:-}/${GITHUB_REPOSITORY:-}/blob/${GITHUB_SHA:-HEAD}" '
      capture("^(?<file>[^:]+):(?<line>[0-9]+):[0-9]+: (?<what>.*)$")
      | "| [\(.file | split("/") | last):\(.line)](\($at)/\(.file)#L\(.line)) | <code>\(.what | @html | gsub("(?<c>[|`*_\\[\\]\\\\~$])"; "&#\(.c | explode[0]);"))</code> |"
    ' "$out/missed.txt"
    echo
    echo "見逃しても、不具合とは限らない(断る文だけが変わる、など)。\`tests/core/\` の試験が気付くこともある。"
  fi
  [ "$missed" = 0 ] || note warning "試験が見逃した間違いが $missed 個ある(測った $((all - rest - broken)) 個のうち)。実行のまとめのページに一覧がある"
  [ -z "$late" ] || note notice "15 分で終わらず、$rest 個は測っていない"
  ;;
*)
  echo "使い方: mutants.sh run <base> <フォルダ> <いつまで> | summary <フォルダ>" >&2
  exit 1
  ;;
esac
