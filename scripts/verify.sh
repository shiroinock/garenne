#!/usr/bin/env bash
# 人が使っている garenne に触らずに、このチェックアウトの garenne を動かして確かめるための置き場を作る・止める
# (使い方は docs/verify/)。
#
#   scripts/verify.sh new               置き場を作り、場所を出す(先に cargo build で target/debug を作っておく)
#   scripts/verify.sh app <置き場> <GARENNE_SELFTEST の値> [秒]
#                                       画面を立て、試しの手順が終わるまで(か、秒まで)待つ。画面は動いたまま残す
#   scripts/verify.sh stop <置き場>     置き場で立てた画面・本体・持ち手を止め、止まったことを確かめる
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
die() { echo "verify.sh: $*" >&2; exit 1; }

# 引数の置き場が、new で作ったものかを確かめて、環境を読む
enter() {
  case "${1:-}" in /tmp/gv.*) ;; *) die "置き場(new が出した /tmp/gv.…)を渡す: ${1:-無し}" ;; esac
  [ -f "$1/env.sh" ] || die "置き場でない: $1"
  # shellcheck disable=SC1091
  . "$1/env.sh"
}

new() {
  local g path b
  for b in garenne garenne-pty; do
    [ -x "$root/target/debug/$b" ] || die "target/debug/$b が無い。先に nix develop -c cargo build を流す"
  done
  # ソケットの場所の長さに上限があるので、短い場所にする
  g="$(mktemp -d /tmp/gv.XXXXXX)"
  mkdir -p "$g/bin" "$g/work"
  # 本物の claude と codex を呼ばないための偽物。認証を聞かれたらサブスクリプションと答え、対話で立てられたら待つだけ。
  # 非対話(review と verify の段)では失敗する。決まった答えを返させたいときは書き換える
  cat > "$g/bin/claude" <<'EOF'
#!/bin/sh
case "$*" in
*'auth status'*) echo '{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max"}'; exit 0 ;;
*'login status'*) echo 'Logged in using ChatGPT' >&2; exit 0 ;;
*schema*) echo '試しの偽物なので答えない' >&2; exit 1 ;;
*/usage*) echo '{"result":"Current session: 41% used · resets 11:59pm (UTC)\\nCurrent week (all models): 13% used · resets Jan 1, 2100 at 2pm (UTC)"}'; exit 0 ;;
*app-server*) read -r _; read -r _; read -r _
  echo '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":6,"windowDurationMins":10080,"resetsAt":4102495200}}}}'; exit 0 ;;
esac
echo '試しの偽物'
exec sleep 86400
EOF
  chmod +x "$g/bin/claude"
  cp "$g/bin/claude" "$g/bin/codex"
  # 人のペインのラッパーを外す
  path="$(printf %s "$PATH" | tr : '\n' | grep -v '/garenne/wrap/' | paste -sd: -)"
  # 人の garenne を指す変数を引き継がないよう、GARENNE_* は外してから決める。ワークフローの段の印(GARENNE_STEP_*)は、
  # 段が残した子を本体が見つけて止めるのに要るので、残す
  {
    # 展開は、読む側のシェルでする
    # shellcheck disable=SC2016,SC2028
    echo 'for v in $(env | sed -n "s/^\(GARENNE_[A-Z_]*\)=.*/\1/p" | grep -v "^GARENNE_STEP_"); do unset "$v"; done'
    printf 'export %s=%q\n' \
      G "$g" \
      GARENNE_CORE_SOCK "$g/core.sock" GARENNE_SCREEN_SOCK "$g/screen.sock" GARENNE_PTY_SOCK "$g/pty.sock" \
      GARENNE_DATA_DIR "$g/data" GARENNE_WORKTREES "$g/wt" GARENNE_CODEX_BIN "$g/bin/codex" \
      XDG_CONFIG_HOME "$g/config" XDG_STATE_HOME "$g/state" XDG_CACHE_HOME "$g/cache" \
      GARENNE_BIN "$root/target/debug/garenne" \
      GARENNE_PTY "$root/target/debug/garenne-pty" GARENNE_PTY_BIN "$root/target/debug/garenne-pty" \
      PATH "$g/bin:$path"
  } > "$g/env.sh"
  echo "$g"
}

app() {
  local mode="${2:-}" wait="${3:-40}" bin="$root/app/.build/debug/Garenne" pid
  enter "${1:-}"
  [ -n "$mode" ] || die "GARENNE_SELFTEST の値を渡す"
  [ -x "$bin" ] || die "app/.build/debug/Garenne が無い。先に swift build --package-path app を流す"
  stop_app
  mkdir -p "$G/shots/$mode" "$G/files"
  SHELL=/bin/sh GARENNE_SELFTEST="$mode" GARENNE_SELFTEST_SHOTS="$G/shots/$mode" GARENNE_SELFTEST_FILES="$(cd "$G/files" && pwd -P)" nohup "$bin" > "$G/$mode.log" 2>&1 &
  pid=$!
  echo "$pid" > "$G/app.pid"
  for ((i = 0; i < wait; i++)); do
    sleep 1
    if grep -q 'SELFTEST done' "$G/$mode.log"; then break; fi
    kill -0 "$pid" 2>/dev/null || die "画面が途中で終わった(記録: $G/$mode.log)"
  done
  grep SELFTEST "$G/$mode.log" || die "試しの手順が動いていない(記録: $G/$mode.log)"
  echo "記録: $G/$mode.log  撮ったもの: $G/shots/$mode"
}

# PID が $1 のプロセスを止め、いなくなるのを待つ(本体は、受けた頼みが済むのを 30 秒まで待ってから終わる)
end() {
  kill "$1" 2>/dev/null || return 0
  for ((i = 0; i < 400; i++)); do
    kill -0 "$1" 2>/dev/null || return 0
    sleep 0.1
  done
  die "PID $1 が止まらない"
}

stop_app() {
  local pid
  [ -f "$G/app.pid" ] || return 0
  pid="$(cat "$G/app.pid")"
  # 番号を使い回した別のものを止めないように、中身も見る
  case "$(ps -o command= -p "$pid" 2>/dev/null)" in "$root/app/.build/debug/Garenne"*) end "$pid" ;; esac
  rm -f "$G/app.pid"
}

stop() {
  local pid s
  enter "${1:-}"
  command -v lsof > /dev/null || die "lsof が無いので、止める相手を見つけられない"
  # 画面は、本体が止まると立て直すので、先に止める
  stop_app
  for s in core pty; do
    [ -S "$G/$s.sock" ] || continue
    for pid in $(lsof -t "$G/$s.sock" 2>/dev/null | sort -u); do end "$pid"; done
  done
  for s in core pty; do
    [ -z "$(lsof -t "$G/$s.sock" 2>/dev/null || true)" ] || die "$G/$s.sock を持つものが残っている"
  done
  echo "止まった。置き場は残してある: $G"
}

case "${1:-}" in
  new) new ;;
  app) shift; app "$@" ;;
  stop) shift; stop "$@" ;;
  *) die "使い方: verify.sh new | app <置き場> <試し> [秒] | stop <置き場>" ;;
esac
