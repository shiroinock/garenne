#!/usr/bin/env bash
# 画面の試し(docs/verify/app.md)を1つずつ続けて流し、終わりに、通ったか・秒数・BAD の行を表で出す。
#
#   scripts/verify-all.sh <出す先のフォルダ> all|<試し>...
#   scripts/verify-all.sh list                             流せる試しの名前を出す
#
# 1つ落ちても、残りを流す。落ちたものが1つでもあれば、0 でない値で終わる。試しごとに新しい置き場を作り、終わったら止める。
# 出す先には、試しごとに、撮った画像と記録を置く。先に nix develop -c cargo build と swift build --package-path app を流しておく。
#
# GitHub の Mac だけで動く。人の Mac では、出てしまった窓やクラッシュの知らせが人の邪魔になるので、落ちたら止まる
# scripts/verify.sh app で、変えたところに当たるものだけを流す。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
verify="$root/scripts/verify.sh"
die() { echo "verify-all.sh: $*" >&2; exit 2; }

# 試し・用意(下の prepare)・待つ上限の秒。用意と秒は、docs/verify/app.md の表に合わせる。
# 入れていないもの:kanban-speed(速さは、ほかと比べられる Mac でしか測れない)・prompt(本物の Claude Code と Codex のログインが要る)
trials='
switcher flow 60
palette kanban 150
views sessions 200
asks flow 40
pictures pictures 60
phone phone 60
phone-operate answer 60
notify answer 60
skills sessions 60
zoom sessions 60
zoomback sessions 180
desk kanban 120
handed handed 60
quote quote 120
status sessions 60
monitor sessions 80
answer answer 130
answer-out answer 80
kanban kanban 150
image sessions 80
viewer viewer 80
1 sessions 17
detach sessions 40
keys sessions 40
search sessions 60
'

icon=/System/Library/CoreServices/Finder.app/Contents/Resources/Finder.icns

# 置き場 $2 に、用意 $1 をする
prepare() {
  case "$1" in kanban | answer | handed | phone) "$verify" "$1" "$2"; return ;; esac
  # shellcheck disable=SC1091
  . "$2/env.sh"
  local desk t
  if [ "$1" = quote ]; then
    # 引用を受け取れるエージェント(受けたものは got-*.bin に残る)
    mv "$G/bin/claude" "$G/bin/claude.old"
    cp "$root/scripts/verify-agent.py" "$G/bin/claude"
    chmod +x "$G/bin/claude"
  fi
  desk="$("$GARENNE_BIN" start claude --role desk --cwd "$G/work" hi)"
  "$GARENNE_BIN" start claude --role implement --cwd "$G/work" hi
  "$GARENNE_BIN" notify --to "$desk" メモ
  case "$1" in
  sessions) ;;
  quote) GARENNE_SESSION_ID="$desk" "$GARENNE_BIN" ask 並べ方をどちらにするか --option 左 "一覧と近い" --option 右 "本文と近い" --background 左がよい。 ;;
  pictures)
    sips -s format png "$icon" --out "$G/a.png"
    sips -s format png "$icon" --out "$G/b.png"
    GARENNE_SESSION_ID="$desk" "$GARENNE_BIN" ask 画像はよいか --option はい "この画像のまま出す" --option いいえ "撮り直す" --background "$(printf '前:%s\n後:%s' "$G/a.png" "$G/b.png")"
    ;;
  viewer)
    mkdir -p "$G/files" "$G/linked"
    printf 'let a = 1\n// 見本\n' > "$G/files/a.swift"
    printf '# 題\n\n- 一\n- 二\n' > "$G/files/b.md"
    sips -s format png "$icon" --out "$G/files/c.png"
    sips -s format pdf "$G/files/c.png" --out "$G/files/d.pdf"
    printf '<h1>HTML</h1><p>見本</p>' > "$G/files/e.html"
    printf 'a,b\n1,2\n' > "$G/files/f.csv"
    echo '# リンクの先' > "$G/linked/x.md"
    ln -s "$G/linked" "$G/files/z-link"
    ;;
  flow)
    # 人が決める質問が1つできる、止まったワークフロー(docs/verify/core.md)
    mkdir -p "$G/repo" "$G/config/garenne/workflows"
    git -C "$G/repo" init -q -b main
    git -C "$G/repo" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m x
    printf 'description = "必ず落ちる"\n[[step]]\nid = "bad"\nkind = "script"\nrun = ["false"]\n' > "$G/config/garenne/workflows/bad.toml"
    t="$("$GARENNE_BIN" task new --cwd "$G/repo" 試しのタスク)"
    "$GARENNE_BIN" task flow start bad --task "$t"
    sleep 2
    "$GARENNE_BIN" task word "$t/flow-1" '試しを続けてよいですか?' 自動の検査に通りませんでした。
    "$GARENNE_BIN" task raise "$t/flow-1" 手元では直せない
    ;;
  *) die "知らない用意: $1" ;;
  esac
}

# 表に出すための、1行の文(色の印と、GitHub の表の区切りを外す)
cell() {
  python3 -I -c '
import re, sys
text = re.sub(r"\x1b\[[0-9;]*m|[\x00-\x09\x0b-\x1f]", "", sys.stdin.buffer.read().decode("utf-8", "replace"))
lines = [re.sub(r"[|`<>]", "/", l)[:300] for l in text.splitlines() if l.strip()]
sys.stdout.buffer.write("<br>".join(lines[:10] + (["ほか %d 行" % (len(lines) - 10)] if len(lines) > 10 else [])).encode())'
}

# 試し $1 の記録 $2 が、docs/verify/app.md の「終わりと、見るところ」のとおりか。違えば、わけを出す。
# done が出ても、見るところが違うことがあるものは、ここで見る
judge() {
  local end='SELFTEST done' want=
  case "$1" in
  1) end='SELFTEST space2-gone' ;;
  # 質問が1つだけの置き場では、答え終えたところで止まる
  asks) end='SELFTEST answered' want='SELFTEST answered .*asks=\[\]' ;;
  switcher) want='SELFTEST desk .*focused=メインエージェント' ;;
  # 2回目に立てたとき、デタッチしたシェルが、変数を持ったまま戻る
  detach) want='SELFTEST kept mark=still-here' ;;
  esac
  grep -q "$end" "$2" 2>/dev/null || { echo '終わりまで行かない'; return; }
  [ -z "$want" ] || grep -q "$want" "$2" || echo "見るところが違う($want が無い)"
}

failed=0
unseen=0
rows=
# 試し $1 を、用意 $2・上限 $3 秒で流し、表に1行足す
one() {
  local name="$1" out="$dest/$1" g began=$SECONDS ready result bad shots wrong
  mkdir -p "$out"
  echo "::group::$name"
  if ! g="$("$verify" new)"; then
    result='置き場を作れない' bad=
  # 別に立てる(if の中で呼ぶと set -e が効かず、途中で落ちても続いてしまう)
  elif ! "$0" prepare "$2" "$g" > "$out/prepare.log" 2>&1; then
    result='用意が落ちた' bad="$(tail -n 3 "$out/prepare.log" | cell)"
    ready=$((SECONDS - began))
  else
    ready=$((SECONDS - began))
    result=通った
    "$verify" app "$g" "$name" "$3" > "$out/run.log" 2>&1 || result=落ちた
    if [ "$name" = detach ] && [ "$result" = 通った ]; then
      # 立ち上げ直したあとを見る。1回目の記録は、同じ名前に上書きされるので写しておく
      cp "$g/detach.log" "$out/first.log"
      "$verify" app "$g" "$name" "$3" >> "$out/run.log" 2>&1 || result=落ちた
    fi
    bad="$( (grep -hE '(SELFTEST|WATCH) BAD' "$g/$name.log" "$g/watch.log" "$out/first.log" || true; grep '^verify.sh: ' "$out/run.log" || true) 2>/dev/null)"
    wrong="$(judge "$name" "$g/$name.log")"
    if [ -n "$bad$wrong" ]; then
      result=落ちた
    elif [ "$result" = 通った ]; then
      bad="$(grep -h 'SELFTEST skip' "$g/$name.log" || true)"
      [ -z "$bad" ] || result=一部を見ていない
      # 何が届いたかを記録に出すだけで、良し悪しを決めない
      [ "$name" != keys ] || { result=記録だけ; bad="keys.log を見る"; }
    fi
    bad="$(printf '%s\n%s\n' "$wrong" "$bad" | cell)"
  fi
  if [ -n "$g" ]; then
    # 止め切れなければ、次の試しに混ざりうるので、落ちたとする
    "$verify" stop "$g" > "$out/stop.log" 2>&1 || case "$result" in 通った | 一部を見ていない | 記録だけ) result='止め切れない' ;; esac
    cp "$g"/*.log "$out/" 2>/dev/null || true
    [ ! -d "$g/shots/$name" ] || cp -R "$g/shots/$name" "$out/shots"
  fi
  case "$result" in
  通った) ;;
  一部を見ていない | 記録だけ) unseen=$((unseen + 1)) ;;
  *) failed=$((failed + 1)); tail -n 40 "$out/run.log" "$out/prepare.log" 2>/dev/null || true ;;
  esac
  echo "::endgroup::"
  echo "$name: $result ($((SECONDS - began)) 秒)"
  # 絵が無い試しもある
  shots="$( (find "$out/shots" -name '*.png' 2>/dev/null || true) | wc -l | tr -d ' ')"
  rows="$rows| $name | $result | ${ready:--} | $((SECONDS - began - ${ready:-0})) | $shots | $bad |
"
}

[ "${1:-}" != list ] || { echo "$trials" | awk 'NF { print $1 }'; exit 0; }
[ "${GITHUB_ACTIONS:-}" = true ] || die "GitHub の Mac だけで動く。手元では scripts/verify.sh app を使う"
[ "${1:-}" != prepare ] || { prepare "$2" "$3"; exit 0; }
[ $# -ge 2 ] || die "使い方: verify-all.sh <出す先のフォルダ> all|<試し>..."
mkdir -p "$1"
dest="$(cd "$1" && pwd)"
shift
# shellcheck disable=SC2046
[ "$*" != all ] || set -- $(echo "$trials" | awk 'NF { print $1 }')
# 名前の間違いは、流し始める前に断る
for name in "$@"; do
  echo "$trials" | awk -v n="$name" 'NF && $1 == n { found = 1 } END { exit !found }' || die "知らない試し: $name"
done
for name in "$@"; do
  # shellcheck disable=SC2046
  one $(echo "$trials" | awk -v n="$name" 'NF && $1 == n')
done

table="$(printf '## 画面の試し:%s のうち %s が落ちた。ほかに %s は、通ったとは言えない(全部で %s 秒)\n\n| 試し | 結果 | 用意(秒) | 試し(秒) | 絵 | BAD の行・見ていないもの |\n|---|---|---|---|---|---|\n%s' "$#" "$failed" "$unseen" "$SECONDS" "$rows")"
echo "$table" | tee "$dest/summary.md"
[ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "$table" >> "$GITHUB_STEP_SUMMARY"
[ "$failed" = 0 ]
