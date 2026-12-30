#!/bin/bash
# Garenne.app を置き、前の版を残し、1回で戻す。scripts/app.sh が使い、`<データの置き場>/apps/back` にも写しを置く(アプリも
# 今の garenne も壊れていて、リポジトリが無くても戻せるように、macOS に入っているものだけで書く)。
#
#   back                 直前まで使っていた版に戻す(もう一度流すと、元の版に戻る)
#   back <版>            その版にする(back --list の左の列。頭の一部でもよい)
#   back --list          残してある版を出す(使ったのが新しい順)
#     --yes              失うものがあるか、分からないときも、聞かずに戻す
#     --kill             アプリが閉じなければ、止める(送れていない答えがあれば、失われる)
#     --app <場所>       アプリの場所(既定は、最後に置いた場所)
#     --no-open          アプリを開かない
#   app-swap.sh check <新しい版の garenne> <アプリ>     入れ替える前に、いまの版に戻せるかを言う(0 戻せる、3 分からない、4 失うものがある)
#   app-swap.sh install <新しいアプリ> <置く場所>       いまのアプリを残してから、置く(新しいアプリは、もう版のフォルダにあるものでもよい)
#
# 動いているエージェントは、持ち手の中で動き続ける(持ち手は替えない)。画面は閉じて開き直し、本体は立て直す。
set -euo pipefail
PATH="/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

data="${GARENNE_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/garenne}"
apps="$data/apps"
layout="${XDG_STATE_HOME:-$HOME/.local/state}/garenne/screen/layout.json"
# 残す数(いま置いてあるものは数えない)
keep=3

die() { echo "$*" >&2; exit 1; }
plist() { /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null; }
name_of() { plist "$1" GarenneVersion || echo "版の分からないアプリ"; }

# アプリの版と、中身の印。未コミットのまま組み立てたものは、版が同じでも中身が違うので、印でも見分ける
key_of() {
  local build sum
  build="$(plist "$1" CFBundleVersion)" || return 1
  case "$build" in "" | *[!0-9.]*) return 1 ;; esac
  sum="$(cat "$1/Contents/Info.plist" "$1/Contents/MacOS/Garenne" 2>/dev/null | shasum -a 256 | cut -c1-6)" || return 1
  echo "$build-$sum"
}

# そのアプリの本体。Info.plist に無ければ(リリースで配るもの)、自分の版のフォルダの core
core_of() {
  local key
  plist "$1" GarenneGARENNE_BIN && return
  [ -d "$1" ] && key="$(key_of "$1")" && echo "$apps/$key/core/bin/garenne"
}

# 残してある版(使ったのが新しい順)
kept() {
  local d
  for d in "$apps"/*/Garenne.app; do
    d="$(dirname "$d")"
    [ ! -d "$d/Garenne.app" ] || echo "$(cat "$d/used" 2>/dev/null || echo 0) $(basename "$d")"
  done | sort -k1,1nr | cut -d' ' -f2
}

note() {
  printf '{"v":1,"at":"%s","did":"%s","from":"%s","to":"%s"}\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" "$2" "$3" >> "$apps/log.jsonl"
}

# 入れ替えが2つ重ならないようにする
lock() {
  local pid
  mkdir -p "$apps"
  chmod 700 "$apps"
  if [ -d "$apps/.lock" ]; then
    # 落ちて残ったものは片付ける(番号が無いのは、作った直後か、書く前に落ちたもの)
    [ -s "$apps/.lock/pid" ] || sleep 1
    pid="$(cat "$apps/.lock/pid" 2>/dev/null || true)"
    if [ -z "$pid" ] || ! kill -0 "$pid" 2>/dev/null; then rm -rf "$apps/.lock"; fi
  fi
  mkdir "$apps/.lock" 2>/dev/null || die "ほかの入れ替えが動いている(PID $(cat "$apps/.lock/pid" 2>/dev/null))"
  trap 'rm -rf "$apps/.lock"' EXIT
  echo $$ > "$apps/.lock/pid"
}

# いまの版の garenne $1 が書いた記録を、前の版の garenne $2 が読めるか。わけを出し、終了コードで返す
compare() {
  local code=0
  if [ ! -x "$1" ]; then
    echo "前の版に戻せるか、分からない"
    echo "- いまの版の garenne が無い: ${1:-(アプリから読めない)}"
    return 3
  fi
  "$1" records --compare "$2" 2>/dev/null || code=$?
  case $code in 0 | 3 | 4) return $code ;; esac
  echo "前の版に戻せるか、分からない"
  echo "- いまの版の garenne が、比べられなかった(コード $code)"
  return 3
}

nix_store() {
  local n
  for n in "$(command -v nix-store || true)" /run/current-system/sw/bin/nix-store /nix/var/nix/profiles/default/bin/nix-store; do
    if [ -x "$n" ]; then
      "$n" "$@"
      return
    fi
  done
  echo "nix-store が見つからない" >&2
  return 1
}

# アプリ $1(印は $2)を残す。もうあれば、使った順だけを新しくする。残せなければ 1
save() {
  local app="$1" dir="$apps/$2" tmp="$apps/.new.$$" core
  if [ ! -d "$dir/Garenne.app" ]; then
    rm -rf "$tmp"
    mkdir -p "$tmp" "$dir" || return 1
    # APFS なら、中身を写さずに済む(-c)。使えなければ、ふつうに写す
    if ! cp -Rc "$app" "$tmp/Garenne.app" 2>/dev/null; then
      rm -rf "$tmp/Garenne.app"
      cp -R "$app" "$tmp/Garenne.app" || return 1
    fi
    # 本体(core)が先にあることがあるので、フォルダごとは替えない
    mv "$tmp/Garenne.app" "$dir/Garenne.app" || return 1
    rm -rf "$tmp"
  fi
  { wc -l < "$apps/log.jsonl" 2>/dev/null || echo 0; } | tr -d ' ' > "$dir/used"
  # この版で使っていた画面の並び(前の版が、新しい版の書いた並びを読めないとき、人が手で戻せるように)
  cp "$layout" "$dir/layout.json" 2>/dev/null || true
  # 本体も、store の掃除で消えないように根を残す(前に作り損ねていれば、作り直す)
  core="$(core_of "$app" || true)"
  case "$core" in
    /nix/store/*)
      core="/nix/store/$(printf '%s' "${core#/nix/store/}" | cut -d/ -f1)"
      if [ "$(readlink "$dir/core" 2>/dev/null)" != "$core" ] && ! nix_store --realise "$core" --add-root "$dir/core" > /dev/null; then
        echo "本体を残せない(store の根を作れない): $core" >&2
        return 1
      fi
      ;;
  esac
}

# その版を、動いているものが使っているか:本体や持ち手そのものと、エージェントが立つときに渡された部品(mod など)の場所。
# 持ち手は会話を落とさないために替えないので、何版も前のものが動いていることがある
in_use() {
  local core
  if grep -qF "$apps/$1/" <<< "$running"; then return 0; fi
  core="$(readlink "$apps/$1/core" 2>/dev/null || true)"
  [ -n "$core" ] && grep -qF "$core/" <<< "$running"
}

# 使ったのが古いものから消し、`keep` 個だけ残す。$1 は、いま置いてある版(数えず、消さない)
prune() {
  local n=0 k running
  # 見られなければ、消さない
  running="$(ps -axww -o comm= -o command=)" && [ -n "$running" ] || return 0
  for k in $(kept); do
    [ "$k" != "$1" ] || continue
    n=$((n + 1))
    if [ "$n" -gt "$keep" ] && ! in_use "$k"; then rm -rf "${apps:?}/$k"; fi
  done
}

# アプリ $1 を $2 に置く。途中で止まっても、前のアプリを壊さない。$3 があれば、置いてあったものは残せていないので、よけておく
place() {
  local tmp="$2.tmp.$$" old="$2.old.$$"
  rm -rf "$tmp" "$old"
  cp -Rc "$1" "$tmp" 2>/dev/null || { rm -rf "$tmp"; cp -R "$1" "$tmp"; }
  [ ! -e "$2" ] || mv "$2" "$old"
  mv "$tmp" "$2" || { [ ! -e "$old" ] || mv "$old" "$2"; die "置けない: $2"; }
  if [ -n "${3:-}" ] && [ -e "$old" ]; then
    rm -rf "$apps/unsaved.app"
    mv "$old" "$apps/unsaved.app" && echo "残せなかったアプリは、$apps/unsaved.app によけた" >&2
  fi
  rm -rf "$old"
  # LaunchServices に、書き換えた Info.plist を読み直させる。lsregister は PATH に無く、macOS のこの場所にしか無い
  if [ -z "${GARENNE_SWAP_TEST:-}" ]; then
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$2" || true
  fi
}

pids() { ps -axo pid=,comm= | awk -v exe="$1/Contents/MacOS/Garenne" '{ p = $1; sub(/^ *[0-9]+ +/, ""); if ($0 == exe) print p }'; }

gone() { # <PID> <待つ 0.1 秒の数>
  local i
  for ((i = 0; i < $2; i++)); do
    kill -0 "$1" 2>/dev/null || return 0
    sleep 0.1
  done
  return 1
}

# アプリを閉じる。閉じないのは、送れていない答えを見せているのかもしれないので、--kill が無ければ、何も替えずに終わる
quit() {
  local pid
  for pid in $(pids "$1"); do
    if [ -n "${GARENNE_SWAP_TEST:-}" ]; then
      kill -HUP "$pid" 2>/dev/null || true
    else
      osascript -l JavaScript -e "ObjC.import('AppKit'); const a = \$.NSRunningApplication.runningApplicationWithProcessIdentifier($pid); a.isNil() ? false : a.terminate" > /dev/null 2>&1 || true
    fi
    gone "$pid" "${GARENNE_SWAP_WAIT:-200}" && continue
    [ -n "$kill_it" ] || die "アプリが閉じない(PID $pid)。送れていない答えが画面に出ていないか見て、固まっているだけなら --kill を付けて流し直す。まだ何も替えていない"
    kill -TERM "$pid" 2>/dev/null || true
    gone "$pid" 50 || kill -KILL "$pid" 2>/dev/null || true
    gone "$pid" 50 || die "アプリを止められない(PID $pid)。まだ何も替えていない"
  done
}

# このシェルの環境(エージェントの印や鍵、この台本の PATH)を渡さずに流す。Finder から開いたときと同じに、ログインシェルの環境で
clean() {
  local keep_env=() v
  for v in HOME USER LOGNAME TMPDIR LANG XDG_DATA_HOME XDG_STATE_HOME XDG_CONFIG_HOME GARENNE_DATA_DIR GARENNE_CORE_SOCK \
    GARENNE_SCREEN_SOCK GARENNE_PTY_SOCK GARENNE_USAGE_POLL_MS GARENNE_NAMES_POLL_MS GARENNE_WINDOWS_POLL_MS \
    GARENNE_REVERTS_POLL_MS GARENNE_PHONE_PORT; do
    [ -z "${!v:-}" ] || keep_env+=("$v=${!v}")
  done
  # shellcheck disable=SC2016
  env -i "${keep_env[@]}" SHELL="${SHELL:-/bin/zsh}" PATH=/usr/bin:/bin:/usr/sbin:/sbin "${SHELL:-/bin/zsh}" -l -c 'exec "$0" "$@"' "$@"
}

check() {
  if [ ! -e "$2" ]; then
    echo "前のアプリは無い"
    return 0
  fi
  local core
  if ! core="$(core_of "$2")"; then
    echo "前の版に戻せるか、分からない"
    echo "- いま置いてあるアプリが壊れている: $2"
    return 3
  fi
  compare "$1" "$core"
}

install_app() {
  local from="" unsaved=""
  lock
  if [ -e "$2" ]; then
    if from="$(key_of "$2")"; then
      save "$2" "$from" || die "いまのアプリを残せないので、置かない"
    else
      from=""
      unsaved=1
    fi
  fi
  place "$1" "$2" "$unsaved"
  prune "$(key_of "$2")"
  cp "${BASH_SOURCE[0]}" "$apps/back.new"
  chmod 700 "$apps/back.new"
  mv "$apps/back.new" "$apps/back"
  printf '%s\n' "$2" > "$apps/where"
  note install "$from" "$(key_of "$2")"
}

list() {
  local k now
  now="$(key_of "$app" || true)"
  [ -z "$now" ] || echo "$now  $(name_of "$app")  ← いま"
  for k in $(kept); do [ "$k" = "$now" ] || echo "$k  $(name_of "$apps/$k/Garenne.app")"; done
}

# 戻す先:指された版か、直前まで使っていた版(最後の入れ替えの前のもの。無くなっていれば、使ったのがいちばん新しいもの)
target() { # <指された版> <いまの版>
  local k last
  if [ -n "$1" ]; then
    for k in $(kept); do case "$k" in "$1"*) echo "$k"; return ;; esac; done
    return
  fi
  last="$(tail -1 "$apps/log.jsonl" 2>/dev/null | sed -n 's/.*"from":"\([0-9a-f.-]*\)".*/\1/p')"
  for k in $last $(kept); do
    # 本体が無くなった版は選ばない(指されたときは、無いと言う)
    if [ "$k" != "$2" ] && [ -x "$(core_of "$apps/$k/Garenne.app" || true)" ]; then
      echo "$k"
      return
    fi
  done
}

back() {
  local want now old core code=0 answer unsaved="" failed=""
  lock
  now="$(key_of "$app" || true)"
  case "${1:+$now}" in "" ) ;; "$1"*) die "もうその版になっている: $now" ;; esac
  want="$(target "$1" "$now")"
  if [ -z "$want" ]; then
    [ -z "$1" ] || die "その版は残っていない: $1(back --list で見る)"
    die "戻せる版が残っていない"
  fi
  old="$apps/$want/Garenne.app"
  core="$(core_of "$old")" || die "その版の garenne が分からない: $old"
  [ -x "$core" ] || die "その版の本体が無い(store から消えている): $core"
  codesign --verify "$old" 2>/dev/null || die "残してあるアプリが壊れている: $old"
  if [ -e "$app" ]; then echo "いま: $(name_of "$app")"; fi
  echo "戻す先: $(name_of "$old")"
  compare "$(core_of "$app" || true)" "$core" || code=$?
  if [ "$code" != 0 ] && [ -z "$yes" ]; then
    [ -t 0 ] || die "このまま戻すなら --yes を付ける"
    printf 'このまま戻すか [y/N] '
    read -r answer
    case "$answer" in y | Y) ;; *) die "戻さなかった" ;; esac
  fi
  # いまのものが壊れていて残せなくても、戻すのは止めない
  if [ -e "$app" ]; then
    if [ -z "$now" ] || ! save "$app" "$now"; then unsaved=1; fi
  fi
  quit "$app"
  place "$old" "$app" "$unsaved"
  note back "$now" "$want"
  prune "$want"
  # 本体を、その版で立て直す。口の版が下がるときも替える(--newer-too を知らない版には、付けずに頼む)
  local more=()
  case "$("$core" restart-stale-core --help 2>/dev/null)" in *--newer-too*) more=(--newer-too) ;; esac
  clean "$core" shell-setup --current > /dev/null || failed=1
  clean "$core" restart-stale-core ${more[@]+"${more[@]}"} || failed=1
  # その版の garenne が、いま動いている本体と話せるか
  clean "$core" sessions > /dev/null || failed=1
  if [ -n "$failed" ]; then
    echo "アプリは $(name_of "$app") に替えたが、本体を立て直せなかった(わけは上)。アプリを開くと、もう一度試す" >&2
  fi
  [ -n "$no_open" ] || clean /usr/bin/open "$app"
  [ -z "$failed" ] || exit 1
  echo "$(name_of "$app") にした。元に戻すなら、もう一度流す"
}

# 終わりの / を落とし、絶対の場所にする
absolute() {
  local p="$1"
  while [ "${p%/}" != "$p" ]; do p="${p%/}"; done
  case "$p" in /*) echo "$p" ;; *) echo "$PWD/$p" ;; esac
}

app="" yes="" no_open="" want="" kill_it="" do_list=""
case "${1:-}" in
  check)
    [ $# = 3 ] || die "使い方: check <新しい版の garenne> <アプリ>"
    check "$2" "$(absolute "$3")"
    exit
    ;;
  install)
    [ $# = 3 ] || die "使い方: install <新しいアプリ> <置く場所>"
    install_app "$(absolute "$2")" "$(absolute "$3")"
    exit
    ;;
esac
while [ $# -gt 0 ]; do
  case "$1" in
    --yes) yes=1 ;;
    --kill) kill_it=1 ;;
    --no-open) no_open=1 ;;
    --app)
      [ $# -ge 2 ] || die "--app の場所が無い"
      shift
      app="$(absolute "$1")"
      ;;
    --list) do_list=1 ;;
    -h | --help)
      sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'
      exit
      ;;
    -*) die "知らない指定: $1(--help で使い方)" ;;
    *) want="$1" ;;
  esac
  shift
done
[ -n "$app" ] || app="$(cat "$apps/where" 2>/dev/null)" || die "アプリの場所が分からない(--app で渡す)"
if [ -n "$do_list" ]; then list; else back "$want"; fi
