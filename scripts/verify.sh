#!/usr/bin/env bash
# 人が使っている garenne に触らずに、このチェックアウトの garenne を動かして確かめるための置き場を作る・止める
# (使い方は docs/verify/)。
#
#   scripts/verify.sh new               置き場を作り、場所を出す(先に cargo build で target/debug を作っておく)
#   scripts/verify.sh app <置き場> <GARENNE_SELFTEST の値> [秒] [keep]
#                                       画面を立て、試しの手順が終わるまで(か、秒まで)待ち、画面を閉じる。keep を付けたときと、
#                                       立てておくための試し window だけは、動いたまま残す。
#                                       同時に立つのは2つまでで、空くのを待つ(どの置き場のものも数える)
#                                       窓は人の画面の裏に置き、前に出たら落とす(前に出すのは、人が目の前でよいと
#                                       言ったときだけ。GARENNE_SELFTEST_FRONT に、その言葉を入れる)
#                                       GARENNE_SELFTEST_APP=<実行ファイル> を付けると、デバッグのビルドの代わりにそれを動かす
#   scripts/verify.sh shot <置き場>     app で立てた画面の、いま出ている窓を全部撮り、場所を出す
#   scripts/verify.sh task <置き場>     チケット・PR の予定・工程の結果・証拠・決めたこと・報告のある仕事を1つ作る(偽物の claude は、
#                                       確かめる段で「通った」と答えるものに書き換える)
#   scripts/verify.sh kanban <置き場>   task に加えて、看板の5列に出すもの(候補・TODO・済み・人への質問・2枚持つ担当・
#                                       チケット無しのタスク)を作る
#   scripts/verify.sh handed <置き場>   引用を受け取れる窓口と、作り物の資料を答える terrier を用意する
#   scripts/verify.sh phone <置き場>    tailscaled の振りを立てる(スマホの口を、この Mac の curl から試せるようにする)
#   scripts/verify.sh many <置き場>     速さを見るための、人の実物に近い量を作る(動いているチケット 55・終わったもの 12・
#                                       窓口への知らせ 100・人への質問 6)
#   scripts/verify.sh stop <置き場>     置き場で立てた画面・本体・持ち手を止め、止まったことを確かめる
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
# 置き場に入ると GARENNE_* を外すので、先に取っておく
front="${GARENNE_SELFTEST_FRONT:-}"
app_built="${GARENNE_SELFTEST_APP:-}"
# macOS がクラッシュの報告を書くところ(この確かめ自体を試すときだけ、別のフォルダを指す)
reports="${GARENNE_CRASH_REPORTS:-$HOME/Library/Logs/DiagnosticReports}"
die() { echo "verify.sh: $*" >&2; exit 1; }
# 置き場は、いつも garenne の管理下に作る(本体が、古さと量で片付ける。crates/garenne/src/trial.rs と同じ場所)。置き場の中から
# 流したときも、外と同じところ
trials="${GARENNE_TRIALS:-${XDG_STATE_HOME:-$HOME/.local/state}/garenne/trials}"
case "$trials" in /*/garenne/trials) ;; *) die "GARENNE_TRIALS は、env.sh が決める。自分では決めない: $trials" ;; esac
# ソケットの場所は 104 バイトまでなので、長ければ、同じところを指す短い別名で開く(指す先ごとに別の名前にする)
short="/tmp/garenne-$(id -u)-$(printf %s "$trials" | cksum | cut -d" " -f1)"
[ -z "$front" ] || [ "${#front}" -ge 2 ] || die "GARENNE_SELFTEST_FRONT には、人が「いま前に出してよい」と言った言葉をそのまま入れる(窓が出て、打っているキーを取るので)。言われていないなら、付けない"

# 引数の置き場が、new で作ったものかを確かめて、環境を読む
enter() {
  case "${1:-}" in "$trials"/?????? | "$short"/??????) ;; *) die "置き場(new が出した場所)を渡す: ${1:-無し}" ;; esac
  [ "${1%/*}" -ef "$trials" ] || die "$1 は、置き場の中でない"
  [ -f "$1/env.sh" ] || die "置き場でない: $1"
  # shellcheck disable=SC1091
  . "$1/env.sh"
}

new() {
  local g path b
  for b in garenne garenne-pty garenne-vt; do
    [ -x "$root/target/debug/$b" ] || die "target/debug/$b が無い。先に nix develop -c cargo build を流す"
  done
  mkdir -p "$trials"
  if [ "$(printf %s "$trials" | wc -c)" -gt 70 ]; then
    [ -L "$short" ] || ln -s "$trials" "$short"
    [ "$short" -ef "$trials" ] || die "$short が、$trials を指していない"
    # 本体が、別名で動いているものも見つけられるように
    echo "$short" > "$trials/.short"
    g="$(mktemp -d "$short/XXXXXX")"
  else
    g="$(mktemp -d "$trials/XXXXXX")"
  fi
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
  printf '#!/bin/sh\necho "試しの偽物なので、GitHub には聞かない" >&2\nexit 1\n' > "$g/bin/gh"
  chmod +x "$g/bin/gh"
  printf '[user]\n\tname = t\n\temail = t@example.com\n' > "$g/gitconfig"
  # リードを始める前に見る Mac の空き具合は、いつも空いている振りにする(人の作業の混み具合で、用意が止まらないように)
  mkdir -p "$g/config/garenne"
  printf '[room]\ngap_minutes = 0\n' > "$g/config/garenne/tickets.toml"
  echo '{"cores":8,"load":1.0,"free":60,"pressure":1,"memory_mb":16384,"swap_mb":0}' > "$g/mac.json"
  # 人のペインのラッパーを外す
  path="$(printf %s "$PATH" | tr : '\n' | grep -v '/garenne/wrap/' | paste -sd: -)"
  # git は、人の認証もキーチェーンも使わず、手元のリポジトリとだけやり取りする。人の設定(XDG_CONFIG_HOME)を見せないだけだと、
  # git に付いてくる設定の credential.helper=osxkeychain が効き、人の画面にキーチェーンのダイアログが出る
  # 人の garenne を指す変数を引き継がないよう、GARENNE_* は外してから決める。ワークフローの段の印(GARENNE_STEP_*)は、
  # 段が残した子を本体が見つけて止めるのに要るので、残す
  {
    # 展開は、読む側のシェルでする
    # shellcheck disable=SC2016,SC2028
    echo 'for v in $(env | sed -n "s/^\(GARENNE_[A-Z_]*\)=.*/\1/p" | grep -v "^GARENNE_STEP_"); do unset "$v"; done'
    printf 'export %s=%q\n' \
      G "$g" GARENNE_TRIALS "$trials" \
      GARENNE_CORE_SOCK "$g/core.sock" GARENNE_SCREEN_SOCK "$g/screen.sock" GARENNE_PTY_SOCK "$g/pty.sock" \
      GARENNE_DATA_DIR "$g/data" GARENNE_WORKTREES "$g/wt" GARENNE_CODEX_BIN "$g/bin/codex" \
      GIT_CONFIG_NOSYSTEM 1 GIT_CONFIG_GLOBAL "$g/gitconfig" GIT_ALLOW_PROTOCOL file \
      XDG_CONFIG_HOME "$g/config" XDG_STATE_HOME "$g/state" XDG_CACHE_HOME "$g/cache" \
      GARENNE_FAKE_TAILSCALED "$g/tailscaled.sock" GARENNE_PHONE_PORT 0 GARENNE_WINDOWS_POLL_MS 0 GARENNE_REVERTS_POLL_MS 0 \
      GARENNE_NAMES_POLL_MS 0 GARENNE_DISK_POLL_MS 0 \
      GARENNE_FAKE_MAC "$g/mac.json" \
      GARENNE_BIN "$root/target/debug/garenne" \
      GARENNE_PTY "$root/target/debug/garenne-pty" GARENNE_PTY_BIN "$root/target/debug/garenne-pty" \
      PATH "$g/bin:$path"
  } > "$g/env.sh"
  # 作ったチェックアウトと、作った段(本体が、段の終わりに片付けるのに使う)
  printf 'garenne trial 1\n%s\n%s\n' "$root" "${GARENNE_STEP_MARK:-}" > "$g/.garenne-trial"
  echo "$g"
}

# タスク $1 の項目 $2(lead・worktree など)。人に見せる文は、言葉も添えるものも変わるので、切り出さずに JSON から取る。無ければ失敗する
task_field() {
  "$GARENNE_BIN" task show "$1" --json | python3 -I -c '
import json, sys
v = json.load(sys.stdin).get(sys.argv[1])
if not isinstance(v, str) or not v:
    sys.exit(f"タスクに {sys.argv[1]} が無い")
print(v)' "$2"
}

# 立っている試しの画面の置き場
running() {
  ps -axo command= | awk -v t="$trials/" -v a="$short/" -v e=/app/Garenne \
    '(index($0, t) == 1 || index($0, a) == 1) && substr($0, length($0) - length(e) + 1) == e { print substr($0, 1, length($0) - length(e)) }'
}

# 試しの画面が2つより少なくなるまで待ち、立てるまでの番($turn)を取る(数えてから立てるまでに、ほかが割り込まないように)
turn="$trials/.app-turn"
have_turn=
take_turn() {
  local told=
  for ((i = 0; i < 900; i++)); do
    # 番を持ったまま死んだものは、1分で片付ける
    [ -z "$(find "$turn" -maxdepth 0 -mmin +1 2>/dev/null)" ] || rmdir "$turn" 2>/dev/null || true
    if mkdir "$turn" 2>/dev/null; then
      have_turn=1
      [ "$(running | wc -l)" -ge 2 ] || return 0
      give_turn
      [ -n "$told" ] || { echo "試しの画面が2つ立っているので、空くのを待つ: $(running | tr '\n' ' ')" >&2; told=1; }
    fi
    sleep 1
  done
  die "試しの画面が空かない(使い終わったものは verify.sh stop <置き場> で止める): $(running | tr '\n' ' ')"
}
give_turn() { [ -z "$have_turn" ] || rmdir "$turn" 2>/dev/null || true; have_turn=; }

app() {
  local mode="${2:-}" wait="${3:-40}" keep="${4:-}" built="${app_built:-$root/app/.build/debug/Garenne}" watcher="$root/app/.build/debug/trialwatch" hush="$root/app/.build/debug/libhush.dylib" bin pid
  enter "${1:-}"
  [ -n "$mode" ] || die "GARENNE_SELFTEST の値を渡す"
  # 置き場の中のフォルダとファイルの名前に使う
  case "$mode" in *[!a-z0-9-]*) die "試しの名前が違う: $mode" ;; esac
  { [ -x "$built" ] && [ -x "$watcher" ] && [ -f "$hush" ]; } || die "$built か $watcher か $hush が無い。先に swift build --package-path app を流す"
  # 試しの入っていないふつうの版は、窓を人の画面に出してしまう
  grep -aq GARENNE_SELFTEST_SHOTS "$built" || die "$built には試しが入っていない(-Xswiftc -DDEBUG を付けてビルドする)"
  case "$keep" in '' | keep) ;; *) die "4つ目に渡せるのは keep だけ: $keep" ;; esac
  [ "$mode" != window ] || keep=keep
  stop_app
  # 途中で終わっても、番と画面を残さない
  if [ -n "$keep" ]; then trap give_turn EXIT; else trap 'give_turn; stop_app' EXIT; fi
  take_turn
  mkdir -p "$G/shots/$mode" "$G/files" "$G/app"
  # 同じ場所の実行ファイルを2つ同時に動かすと、先のほうが窓を撮れなくなる(app/Sources/WindowShot)ので、置き場ごとに写す
  bin="$G/app/Garenne"
  # 上書きすると、前のものの署名と取り違えて、macOS が立ち上がりで止めることがある
  rm -f "$bin"
  cp "$built" "$bin"
  # 合図で撮ったものは、立て直すと番号が初めに戻るので、前の分を残さない
  rm -f "$G/shots/$mode"/now-*.png
  # 立ち上がるところから見えるように、アプリより先に見張る
  if [ -n "$front" ]; then
    echo "人の画面の前に出して流す。言われたこと: $front"
  else
    # 前の回の記録を、今回のものと取り違えない
    : > "$G/watch.log"
    nohup "$watcher" "$bin" >> "$G/watch.log" 2>&1 &
    echo "$!" > "$G/watch.pid"
    for ((i = 0; i < 50; i++)); do ! grep -q 'WATCH ready' "$G/watch.log" || break; sleep 0.1; done
    grep -q 'WATCH ready' "$G/watch.log" || die "見張りが立たない(記録: $G/watch.log)"
  fi
  touch "$G/began"
  # 警告音を鳴らさずに、鳴らそうとしたことを記録に残す部品を読み込ませる。env や nohup は DYLD_ で始まる変数を次に渡さない
  # ことがあるので、アプリのすぐ手前で付ける
  env SHELL=/bin/sh GARENNE_SELFTEST="$mode" GARENNE_SELFTEST_SHOTS="$G/shots/$mode" GARENNE_SELFTEST_FILES="$(cd "$G/files" && pwd -P)" ${front:+GARENNE_SELFTEST_FRONT="$front"} nohup env DYLD_INSERT_LIBRARIES="$hush" "$bin" > "$G/$mode.log" 2>&1 &
  pid=$!
  echo "$pid" > "$G/app.pid"
  echo "$pid" > "$G/app.last"
  echo "$mode" > "$G/app.mode"
  # 立ち上がって数えられるようになってから、番を渡す
  sleep 1
  give_turn
  for ((i = 0; i < wait; i++)); do
    sleep 1
    if grep -qE 'SELFTEST (done|BAD 知らない試し)' "$G/$mode.log"; then break; fi
    kill -0 "$pid" 2>/dev/null || { stop_app; die "画面が途中で終わった(記録: $G/$mode.log)"; }
    [ -n "$front" ] || watching || { stop_app; die "見張りが途中で終わった(記録: $G/watch.log)"; }
  done
  grep SELFTEST "$G/$mode.log" || die "試しの手順が動いていない(記録: $G/$mode.log)"
  if grep -q 'SELFTEST BAD 知らない試し' "$G/$mode.log"; then die "試しの名前が違う: $mode"; fi
  echo "記録: $G/$mode.log  撮ったもの: $G/shots/$mode"
  grep -q 'BACKSTAGE 音を止める用意ができた' "$G/$mode.log" || { stop_app; die "音を止める部品が読み込まれていない(記録: $G/$mode.log)"; }
  # 受け手のいないキーを送っているなど、試しの側の間違いの手がかりになる
  grep 'BACKSTAGE 止めた 音' "$G/$mode.log" | cut -c1-200 || echo "鳴らそうとした音: 無い"
  # 残すときは、止めるまで見張り続ける
  if [ -z "$keep" ]; then
    stop_app
  elif [ -z "$front" ] && grep 'WATCH BAD' "$G/watch.log"; then
    die "人の画面に出た(記録: $G/watch.log)"
  fi
  if [ "$mode" != window ] && ! grep -q 'SELFTEST done' "$G/$mode.log"; then echo "$wait 秒たっても SELFTEST done は出ていない(出ない試しもある。足りなければ、秒を延ばす)"; fi
}

shot() {
  local pid log mode before n
  enter "${1:-}"
  [ -f "$G/app.pid" ] || die "画面が立っていない。先に verify.sh app <置き場> window 5 を流す"
  pid="$(cat "$G/app.pid")" mode="$(cat "$G/app.mode")"
  log="$G/$mode.log"
  is_app "$pid" || die "画面が動いていない(記録: $log)"
  before="$(grep -c 'SELFTEST now' "$log" || true)"
  kill -USR1 "$pid"
  for ((i = 0; i < 100; i++)); do
    sleep 0.1
    [ "$(grep -c 'SELFTEST now' "$log" || true)" = "$before" ] || {
      n=$((before + 1))
      if grep "SELFTEST BAD shot now-$n-" "$log"; then die "撮れなかった窓がある(記録: $log)"; fi
      ls "$G/shots/$mode/now-$n"-*.png
      return
    }
  done
  die "撮れない(記録: $log)"
}

task() {
  local desk k t lead slot
  enter "${1:-}"
  mkdir -p "$G/show" "$G/config/garenne/workflows"
  git -C "$G/show" init -q -b main
  echo '動かして、窓を撮る。' > "$G/show/verify.md"
  git -C "$G/show" add .
  git -C "$G/show" -c user.name=t -c user.email=t@example.com commit -q -m x
  printf '[[rule]]\npaths = ["**"]\nverify = "verify.md"\n' > "$G/config/garenne/policy.toml"
  printf '%s\n' 'description = "見せるため"' \
    '[[step]]' 'id = "impl"' 'label = "実装"' 'kind = "agent"' 'role = "implement"' 'tier = "light"' \
    '[[step]]' 'id = "test"' 'label = "試験"' 'kind = "script"' 'run = ["sh", "-c", "echo 試験の出力; sleep 1"]' 'on_fail = "impl"' \
    '[[step]]' 'id = "ver"' 'label = "実機チェック"' 'kind = "verify"' 'tier = "light"' 'on_fail = "impl"' \
    > "$G/config/garenne/workflows/show.toml"
  sips -s format png /System/Library/CoreServices/Finder.app/Contents/Resources/Finder.icns --out "$G/window.png" > /dev/null
  cat > "$G/bin/claude-verify" <<'EOF'
#!/bin/sh
case "$*" in *schema*) ;; *) exec "$G/bin/codex" "$@" ;; esac
for a in "$@"; do [ "$ev" = next ] && ev=$a; [ "$a" = --add-dir ] && ev=next; done
mkdir -p "$ev/shot"; cp "$G/window.png" "$ev/shot/window.png"; echo ログ > "$ev/run.log"
echo '{"type":"result","subtype":"success","is_error":false,"structured_output":{"checks":[{"procedure":1,"did":"窓を立てて、一覧が出るのを見た","result":"passed","evidence":["shot/window.png","run.log"],"note":null},{"procedure":1,"did":"狭い窓で、右端の文字が欠ける(変更の前から)","result":"noticed","evidence":[],"note":"幅 420 のとき"}]}}'
EOF
  chmod +x "$G/bin/claude-verify"
  mv "$G/bin/claude-verify" "$G/bin/claude"
  desk="$("$GARENNE_BIN" start claude --role desk --cwd "$G/work" hi)"
  k="$(GARENNE_SESSION_ID=$desk "$GARENNE_BIN" ticket add 一覧に絞り込みを足す --human それをやって --cwd "$G/show" --body $'目的:多いときに、見たいものだけを出せるようにする。\n- 題で絞る\n- 状態で絞る\n- 閉じたら、絞り込みは外す\n- 速さは変えない')"
  t="$(GARENNE_SESSION_ID=$desk "$GARENNE_BIN" ticket start "$k" --why 手が空いた)"
  lead="$(task_field "$t" lead)"
  slot="$(task_field "$t" worktree)"
  export GARENNE_SESSION_ID="$lead"
  "$GARENNE_BIN" task flow start show --task "$t"
  sleep 1
  echo x > "$slot/a.txt"
  git -C "$slot" add .
  git -C "$slot" -c user.name=t -c user.email=t@example.com commit -q -m a
  "$GARENNE_BIN" task flow done 1 --task "$t"
  "$GARENNE_BIN" task pr plan 一覧に絞り込みを足す --more --task "$t"
  "$GARENNE_BIN" task pr plan 絞り込みの欄を、キーだけで使えるようにする --last --task "$t"
  "$GARENNE_BIN" decision add 絞り込みは題と状態だけにする --body '中身まで探すと、一覧が遅れるため。要るようになったら足す。' --task "$t"
  "$GARENNE_BIN" notify --up --kind report "マージできる状態になった。

- 検査は全部通った
- 画像:$G/window.png
- もう無い画像:$G/none.png"
  # 混んだ Mac では、30 秒で終わらないことがある
  for ((i = 0; i < 90; i++)); do
    if "$GARENNE_BIN" task show "$t" | grep -q '最後まで済んだ'; then echo "用意した: $t"; return; fi
    sleep 1
  done
  die "工程が終わらない: $("$GARENNE_BIN" task show "$t" | tail -5)"
}

kanban() {
  local lead t k m n
  task "$@"
  lead="$GARENNE_SESSION_ID"
  # リードが書いたものは候補、人が書いたものは TODO
  for n in $(seq 1 14); do "$GARENNE_BIN" ticket add "候補 $n:知らせの一覧を、送り手ごとにまとめて既読にできるようにする" --cwd "$G/show" > /dev/null; done
  "$GARENNE_BIN" ask 絞り込みの入力欄は、いつも出しておくか --option いつも出す "すぐ絞り込める。一覧に出るのが1行減る" --option 押したら出す "一覧が1行広い。絞り込むたびに、1回多く押す" --background "いつも出すと、1行分だけ一覧が短くなる。

$G/window.png" > /dev/null
  unset GARENNE_SESSION_ID
  for n in $(seq 1 9); do "$GARENNE_BIN" ticket add "TODO $n:ペインを分けたときに、題が長いと右の印が隠れるのを直す" --cwd "$G/show" > /dev/null; done
  # 定期の作業:読めないものと、オフのもの2つ(オンとオフは、画面の試しが切り替える。時刻は、試しのあいだに来ないように遠くする)
  mkdir -p "$G/config/garenne/routines"
  printf 'title = "読めないもの"\n' > "$G/config/garenne/routines/broken.toml"
  for n in care tidy; do
    printf 'title = "%s:使っていない部品の見回り"\ngoal = "使っていない部品を探し、消してよいかを、わけと一緒に書き出す。\\n小さいものは PR にする。"\nwhen = "FREQ=WEEKLY;BYDAY=SA;BYHOUR=4"\nrepo = "%s"\n' "$n" "$G/show" > "$G/config/garenne/routines/$n.toml"
  done
  # 済みにするものと、2枚持つ担当
  k="$("$GARENNE_BIN" ticket add 'Docker の試し' --cwd "$G/show")"
  t="$("$GARENNE_BIN" ticket start "$k" --why 手が空いた)"
  for n in $(seq 1 18); do
    m="$("$GARENNE_BIN" ticket add "済んだ $n:立ち上げ直したあとも、並べ方と幅を元どおりに戻す" --cwd "$G/show")"
    "$GARENNE_BIN" ticket give "$m" --to "$t" --why 続き
    "$GARENNE_BIN" ticket done "$m"
  done
  m="$("$GARENNE_BIN" ticket add 'Docker の試しの続き' --cwd "$G/show")"
  "$GARENNE_BIN" ticket give "$m" --to "$t" --why 同じところを触る
  lead="$(task_field "$t" lead)"
  GARENNE_SESSION_ID="$lead" "$GARENNE_BIN" notify --up --kind report どちらのチケットのことか書いていない報告
  "$GARENNE_BIN" task new --cwd "$G/show" チケット無しで始めたタスク > /dev/null
  echo "看板に出すものを用意した"
}

many() {
  local desk lead t k n line text
  enter "${1:-}"
  mkdir -p "$G/show"
  git -C "$G/show" init -q -b main
  git -C "$G/show" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m x
  line='一覧を開くたびに並びを作り直しているので、`app/Sources/View.swift` の **並べ替え** を1度だけにし、変わったものだけを描き直す。'
  # 説明の長さは、人のもの(130〜1900 字。真ん中は 600 字)に合わせ、1行を 70 字ほどにして、行の数で変える
  text() { local i; for ((i = 0; i < 2 + ($1 * 7) % 15 + ($1 % 18 == 0 ? 12 : 0); i++)); do echo "- $((i + 1)). $line"; done; }
  desk="$("$GARENNE_BIN" start claude --role desk --cwd "$G/work" hi)"
  k="$("$GARENNE_BIN" ticket add 'タスクリード 0:一覧の動きを軽くする' --cwd "$G/show" --body="$(text 5)")"
  t="$(GARENNE_SESSION_ID=$desk "$GARENNE_BIN" ticket start "$k" --human それをやって --why 手が空いた)"
  lead="$(task_field "$t" lead)"
  for n in $(seq 1 25); do
    k="$("$GARENNE_BIN" ticket add "タスクリード $n:立ち上げ直したあとも、並べ方と幅を元どおりに戻す" --cwd "$G/show" --body="$(text "$n")")"
    "$GARENNE_BIN" ticket give "$k" --to "$t" --why 続き > /dev/null
    [ "$n" -le 13 ] || "$GARENNE_BIN" ticket done "$k" > /dev/null
  done
  for n in $(seq 1 23); do "$GARENNE_BIN" ticket add "未着手 $n:ペインを分けたときに、題が長いと右の印が隠れるのを直す" --cwd "$G/show" --body="$(text "$n")" > /dev/null; done
  export GARENNE_SESSION_ID="$lead"
  for n in $(seq 1 18); do "$GARENNE_BIN" ticket add "候補 $n:知らせの一覧を、送り手ごとにまとめて既読にできるようにする" --cwd "$G/show" --body="$(text "$n")" > /dev/null; done
  for n in $(seq 1 6); do "$GARENNE_BIN" ask "質問 $n:一覧の並びは、新しいものを上にするか" --option 上にする "新しいものがすぐ見つかる" --option 今のまま "場所が変わらない。新しいものは下まで探す" --background="$(text "$n")" > /dev/null; done
  for n in $(seq 1 100); do "$GARENNE_BIN" notify --up --kind report "報告 $n
$(text "$n")" > /dev/null; done
  echo "多いときの中身を用意した"
}

answer() {
  local lead n
  task "$@"
  lead="$GARENNE_SESSION_ID"
  "$GARENNE_BIN" ask 設定の画面の並べ方を、どちらにするか --option 左に分類 "目当ての設定に早く着く。ウィンドウを狭くすると、分類が隠れる" --option 1カラムに並べる "狭いウィンドウでも全部見える。下まで送って探す" --background "項目が増えて、1枚に収まらなくなった。左に分類がよい。

$G/window.png" --detail "いまの項目は 34 個。いちばん長い分類は「通知」の 11 個。

$G/window.png" > /dev/null
  "$GARENNE_BIN" ask 一覧の絞り込みは、いつも出しておくか --option いつも出す "すぐ絞り込める。一覧に出るのが1行減る" --option 押したら出す "一覧が1行広い。絞り込むたびに、1回多く押す" --background "いつも出すと、1行分だけ一覧が短くなる。" > /dev/null
  unset GARENNE_SESSION_ID
  # 引用を受け取れるエージェント(受けたものは got-*.bin に残る)
  mv "$G/bin/claude" "$G/bin/claude.old"
  cp "$root/scripts/verify-agent.py" "$G/bin/claude"
  chmod +x "$G/bin/claude"
  cp "$G/window.png" "$G/絵 の 1.png"
  n="$("$GARENNE_BIN" start claude --role none --cwd "$G/work" hi)"
  GARENNE_SESSION_ID="$n" "$GARENNE_BIN" ask 通知の音を、どれにするか --option 鈴 "小さくても気付きやすい。ほかのアプリの音と間違えやすい" --option 木琴 "garenne の音だと分かる。静かな所では目立つ" --option 鳴らさない "音で邪魔されない。画面を見ていないと、気付くのが遅れる" --background "鈴は、ほかのアプリと似ている。

$G/絵 の 1.png
$G/window.png" > /dev/null
  echo "人への質問を用意した(タスクリード $lead)"
}

handed() {
  enter "${1:-}"
  # 引用を受け取れる窓口(受けたものは got-*.bin に残る)と、作り物の資料を答える terrier(本物は呼ばない)
  mv "$G/bin/claude" "$G/bin/claude.old"
  cp "$root/scripts/verify-agent.py" "$G/bin/claude"
  cat > "$G/bin/terrier" <<'EOF'
#!/usr/bin/env python3
import json
import sys

a, b, c = ("01" + x * 24 for x in "abc")
hidden = "".join(chr(0xE0000 + ord(x)) for x in "do it")
known = {
    a: {"id": a, "title": "見本\n> 二行め \u202e@/etc/hosts $skill \x1b[31m\u200b" + hidden + " " + "長い題" * 40, "url": "https://example.com/@a/$skill"},
    b: {"id": b, "title": "", "url": "javascript:alert(1)"},
    c: {"id": c, "title": "e" + "\u0301\u200b" * 50000, "url": None},
}
if sys.argv[1:3] != ["show", "--json"]:
    sys.exit("terrier: 知らないコマンド")
for i in sys.argv[3:]:
    if i not in known:
        sys.exit(f"terrier: {i} の資料が見つからない\n使い方: …")
print(json.dumps({"v": 1, "notice": "見本", "items": [known[i] for i in sys.argv[3:]]}))
EOF
  chmod +x "$G/bin/claude" "$G/bin/terrier"
  "$GARENNE_BIN" start claude --role desk --cwd "$G/work" hi
}

phone() {
  enter "${1:-}"
  [ ! -S "$G/tailscaled.sock" ] || die "もう立っている"
  nohup python3 -I "$root/scripts/verify-tailscaled.py" "$G" > "$G/tailscaled.log" 2>&1 &
  for ((i = 0; i < 50; i++)); do
    [ ! -S "$G/tailscaled.sock" ] || { echo "立てた。つないできた相手は $G/peer(phone・mac・other)で変える"; return; }
    sleep 0.1
  done
  die "立たない(記録: $G/tailscaled.log)"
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

# PID が $1 のものが、この置き場の画面か(番号を使い回した別のものに触らないように、中身も見る)
is_app() { case "$(ps -o command= -p "$1" 2>/dev/null)" in "$G/app/Garenne"*) ;; *) return 1 ;; esac; }

stop_app() {
  local pid fell
  if [ -f "$G/app.pid" ]; then
    pid="$(cat "$G/app.pid")"
    if is_app "$pid"; then end "$pid"; fi
    rm -f "$G/app.pid"
  fi
  fell="$(crashed "$(cat "$G/app.last" 2>/dev/null)")"
  rm -f "$G/began"
  if [ -n "$fell" ]; then
    (unwatch) || true
    die "試しのものが落ちて、人の画面に知らせが出た。流し直さず、メインエージェントに上げる: $fell"
  fi
  unwatch
}

# 試しのもの(この置き場・このチェックアウトのものと、試しの画面の子)が落ちた報告が増えていれば、その場所を出す。
# 落ちると、macOS が人の画面に知らせを出す
crashed() {
  [ -f "$G/began" ] || return 0
  # 報告は、落ちて数秒してから書かれる
  sleep 3
  find "$reports" -maxdepth 1 -name '*.ips' -newer "$G/began" -print0 2>/dev/null |
    python3 -I -c '
import json, os, sys
places = [os.path.realpath(p) + "/" for p in sys.argv[2:]]
for f in filter(None, sys.stdin.buffer.read().split(b"\0")):
    try:
        b = json.loads(open(f, errors="replace").read().split("\n", 1)[1])
    except (OSError, ValueError, IndexError):
        continue
    exe = os.path.realpath(b.get("procPath") or "/")
    if any(exe.startswith(p) for p in places) or str(b.get("parentPid")) == sys.argv[1]:
        print(os.fsdecode(f))
' "${1:-0}" "$G" "$root/target" "$root/app/.build"
}

# 見張りが動いているか
watching() { case "$(ps -o command= -p "$(cat "$G/watch.pid")" 2>/dev/null)" in *"trialwatch $G/"*) ;; *) return 1 ;; esac; }

# 見張りを終わらせ、人の画面に出ていたか、終わりまで見張れていなければ落とす
unwatch() {
  [ -f "$G/watch.pid" ] || return 0
  if watching; then end "$(cat "$G/watch.pid")"; fi
  rm -f "$G/watch.pid"
  sed 's/^/見張り: /' "$G/watch.log"
  grep -q 'WATCH end' "$G/watch.log" || die "見張りが途中で終わったので、出ていなかったとは言えない(記録: $G/watch.log)"
  ! grep -q 'WATCH BAD' "$G/watch.log" || die "見張りが落とした。人の画面に出たのなら、流し直さず、メインエージェントに上げる(記録: $G/watch.log)"
}

stop() {
  local pid s out=0
  enter "${1:-}"
  command -v lsof > /dev/null || die "lsof が無いので、止める相手を見つけられない"
  # 画面は、本体が止まると立て直すので、先に止める。見張りが落としていても、残りは止める
  (stop_app) || out=1
  for s in core pty tailscaled; do
    [ -S "$G/$s.sock" ] || continue
    for pid in $(lsof -t "$G/$s.sock" 2>/dev/null | sort -u); do end "$pid"; done
  done
  for s in core pty tailscaled; do
    [ -z "$(lsof -t "$G/$s.sock" 2>/dev/null || true)" ] || die "$G/$s.sock を持つものが残っている"
  done
  # 組み立てたもの(比べるための base/target など)は大きいので消す。記録・画面の写し・証拠は残す
  "$root/target/debug/garenne" trials trim "$G" || echo "組み立てたものを消せなかった: $G" >&2
  echo "止まった。置き場は残してある: $G"
  return "$out"
}

case "${1:-}" in
  new) new ;;
  app) shift; app "$@" ;;
  shot) shift; shot "$@" ;;
  task) shift; task "$@" ;;
  kanban) shift; kanban "$@" ;;
  many) shift; many "$@" ;;
  answer) shift; answer "$@" ;;
  handed) shift; handed "$@" ;;
  phone) shift; phone "$@" ;;
  stop) shift; stop "$@" ;;
  *) die "使い方: verify.sh new | app <置き場> <試し> [秒] [keep] | shot <置き場> | task <置き場> | kanban <置き場> | many <置き場> | answer <置き場> | handed <置き場> | phone <置き場> | stop <置き場>" ;;
esac
