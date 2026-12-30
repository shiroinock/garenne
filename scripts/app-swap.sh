#!/bin/bash
# Garenne.app を置き、前の版を残し、1回で戻す。scripts/app.sh が使い、`<データの置き場>/apps/back` にも写しを置く(アプリも
# 今の garenne も壊れていて、リポジトリが無くても戻せるように、macOS に入っているものだけで書く)。
#
#   back                 1つ前の版に戻す(戻したあとにもう一度流すと、元の版に戻る)
#   back <版>            その版にする(back --list の左の列)
#   back --list          残してある版を出す
#     --yes              失うものがあるか、分からないときも、聞かずに戻す
#     --app <場所>       アプリの場所(既定は、最後に置いた場所)
#     --no-open          アプリを開かない
#   app-swap.sh check <新しい版の garenne> <アプリ>     入れ替える前に、いまの版に戻せるかを言う(0 戻せる、3 分からない、4 失うものがある)
#   app-swap.sh install <新しいアプリ> <置く場所>       いまのアプリを残してから、置く
#
# 動いているエージェントは、持ち手の中で動き続ける(持ち手は替えない)。画面は閉じて開き直し、本体は立て直す。
set -euo pipefail
PATH="/usr/bin:/bin:/usr/sbin:/sbin:$PATH"
unset GARENNE_SESSION_ID GARENNE_AGENT GARENNE_STATUS_TOKEN GARENNE_BIN GARENNE_PTY

data="${GARENNE_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/garenne}"
apps="$data/apps"
# 残す数(いま置いてあるものは数えない)
keep=3

die() { echo "$*" >&2; exit 1; }
plist() { /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null; }
build_of() { plist "$1" CFBundleVersion; }
name_of() { plist "$1" GarenneVersion || build_of "$1"; }
core_of() { plist "$1" GarenneGARENNE_BIN; }

# 残してある版(新しいものから)
kept() {
  local d
  for d in "$apps"/*/Garenne.app; do [ -d "$d" ] && basename "$(dirname "$d")"; done | sort -t. -k1,1nr -k2,2nr
}

note() {
  printf '{"v":1,"at":"%s","did":"%s","from":"%s","to":"%s"}\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" "$2" "$3" >> "$apps/log.jsonl"
}

# 入れ替えが2つ重ならないようにする
lock() {
  mkdir -p "$apps"
  chmod 700 "$apps"
  # 落ちて残ったものは、持ち主がいなければ片付ける
  if [ -d "$apps/.lock" ] && ! kill -0 "$(cat "$apps/.lock/pid" 2>/dev/null || echo 0)" 2>/dev/null; then rm -rf "$apps/.lock"; fi
  mkdir "$apps/.lock" 2>/dev/null || die "ほかの入れ替えが動いている(PID $(cat "$apps/.lock/pid" 2>/dev/null))"
  echo $$ > "$apps/.lock/pid"
  trap 'rm -rf "$apps/.lock"' EXIT
}

# $1 の garenne が書いた記録を、$2 の garenne が読めるか。わけを出し、終了コードで返す
compare() {
  local code=0
  [ -x "$1" ] || { echo "前の版に戻せるか、分からない"; echo "- いまの版の garenne が無い: $1"; return 3; }
  "$1" records --compare "$2" 2>/dev/null || code=$?
  case $code in
    0 | 3 | 4) return $code ;;
    *)
      echo "前の版に戻せるか、分からない"
      echo "- いまの版の garenne が、比べられなかった(コード $code)"
      return 3
      ;;
  esac
}

# アプリ $1 を残す(同じ版がもうあれば、そのまま)
save() {
  local app="$1" build core dir tmp layout
  build="$(build_of "$app")" || die "版が分からないアプリ: $app"
  case "$build" in "" | *[!0-9.]*) die "版の形が違う: $build" ;; esac
  dir="$apps/$build"
  # この版で使っていた画面の並び(前の版が、新しい版の書いた並びを読めないとき、人が手で戻せるように)
  layout="${XDG_STATE_HOME:-$HOME/.local/state}/garenne/screen/layout.json"
  if [ -d "$dir/Garenne.app" ]; then
    cp "$layout" "$dir/layout.json" 2>/dev/null || true
    return 0
  fi
  tmp="$apps/.new.$$"
  rm -rf "$tmp"
  mkdir -p "$tmp"
  # APFS なら、中身を写さずに済む(-c)。使えなければ、ふつうに写す
  cp -Rc "$app" "$tmp/Garenne.app" 2>/dev/null || { rm -rf "$tmp/Garenne.app"; cp -R "$app" "$tmp/Garenne.app"; }
  # 本体も、store の掃除で消えないように根を残す(根は、置いたあとの場所で作る)
  core="$(core_of "$app" || true)"
  cp "$layout" "$tmp/layout.json" 2>/dev/null || true
  rm -rf "$dir"
  mv "$tmp" "$dir"
  case "$core" in
    /nix/store/*)
      core="/nix/store/$(printf '%s' "${core#/nix/store/}" | cut -d/ -f1)"
      nix_store --realise "$core" --add-root "$dir/core" > /dev/null || die "本体を残せない(store の根を作れない): $core"
      ;;
  esac
}

nix_store() {
  local n
  n="$(command -v nix-store || true)"
  for n in "$n" /run/current-system/sw/bin/nix-store /nix/var/nix/profiles/default/bin/nix-store; do
    [ -x "$n" ] && { "$n" "$@"; return; }
  done
  die "nix-store が見つからない"
}

# 古いものから消し、`keep` 個だけ残す。$1 は、いま置いてある版(数えず、消さない)
prune() {
  local n=0 b
  for b in $(kept); do
    [ "$b" != "$1" ] || continue
    n=$((n + 1))
    [ "$n" -le "$keep" ] || rm -rf "${apps:?}/$b"
  done
}

# アプリ $1 を $2 に置く。途中で止まっても、前のアプリを壊さない
place() {
  local tmp="$2.tmp.$$" old="$2.old.$$"
  rm -rf "$tmp" "$old"
  cp -Rc "$1" "$tmp" 2>/dev/null || { rm -rf "$tmp"; cp -R "$1" "$tmp"; }
  [ ! -e "$2" ] || mv "$2" "$old"
  mv "$tmp" "$2" || { [ ! -e "$old" ] || mv "$old" "$2"; die "置けない: $2"; }
  rm -rf "$old"
  # LaunchServices に、書き換えた Info.plist を読み直させる。lsregister は PATH に無く、macOS のこの場所にしか無い
  if [ -z "${GARENNE_SWAP_TEST:-}" ]; then
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$2" || true
  fi
}

pids() { ps -axo pid=,comm= | awk -v exe="$1/Contents/MacOS/Garenne" '{ p = $1; sub(/^ *[0-9]+ +/, ""); if ($0 == exe) print p }'; }

# アプリを閉じる。ふつうに終わるのを待ち、固まっていれば止める
quit() {
  local pid i
  for pid in $(pids "$1"); do
    osascript -l JavaScript -e "ObjC.import('AppKit'); const a = \$.NSRunningApplication.runningApplicationWithProcessIdentifier($pid); a.isNil() ? false : a.terminate" > /dev/null 2>&1 || true
    for ((i = 0; i < 200; i++)); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
    if kill -0 "$pid" 2>/dev/null; then
      echo "アプリが閉じないので、止める(PID $pid)"
      kill -TERM "$pid" 2>/dev/null || true
      for ((i = 0; i < 50; i++)); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
}

check() {
  local core
  [ -d "$2" ] || { echo "前のアプリは無い"; return 0; }
  core="$(core_of "$2")" || die "アプリの中の garenne が分からない: $2"
  compare "$1" "$core"
}

install_app() {
  local from=""
  lock
  if [ -d "$2" ]; then
    from="$(build_of "$2")"
    save "$2"
  fi
  place "$1" "$2"
  prune "$(build_of "$2")"
  cp "${BASH_SOURCE[0]}" "$apps/back.new"
  chmod 700 "$apps/back.new"
  mv "$apps/back.new" "$apps/back"
  printf '%s\n' "$2" > "$apps/where"
  note install "$from" "$(build_of "$2")"
}

list() {
  local b now=""
  [ ! -d "$app" ] || now="$(build_of "$app")"
  [ -z "$now" ] || echo "$now  $(name_of "$app")  ← いま"
  for b in $(kept); do [ "$b" = "$now" ] || echo "$b  $(name_of "$apps/$b/Garenne.app")"; done
}

back() {
  local want="$1" now="" old core code=0 answer
  lock
  [ ! -d "$app" ] || now="$(build_of "$app")"
  if [ -z "$want" ]; then
    # 戻したあとなら、戻す前の版へ。そうでなければ、いまより古いもののうち、いちばん新しい版へ
    want="$(tail -1 "$apps/log.jsonl" 2>/dev/null | sed -n 's/.*"did":"back","from":"\([0-9.]*\)".*/\1/p')"
    if [ -z "$want" ] || [ ! -d "$apps/$want" ] || [ "$want" = "$now" ]; then
      want="$( (kept; echo "${now:-99999999.0}") | sort -u -t. -k1,1nr -k2,2nr | awk -v now="${now:-99999999.0}" 'seen { print; exit } $0 == now { seen = 1 }')"
    fi
  fi
  [ -n "$want" ] || die "戻せる版が残っていない"
  old="$apps/$want/Garenne.app"
  [ -d "$old" ] || die "その版は残っていない: $want(back --list で見る)"
  [ "$want" != "$now" ] || die "もうその版になっている: $want"
  core="$(core_of "$old")" || die "その版の garenne が分からない: $old"
  [ -x "$core" ] || die "その版の本体が無い(store から消えている): $core"
  codesign --verify "$old" 2>/dev/null || die "残してあるアプリが壊れている: $old"
  echo "$(name_of "$old") にする(いまは ${now:-無し}${now:+ }$([ -z "$now" ] || name_of "$app"))"
  compare "$([ -z "$now" ] || core_of "$app")" "$core" || code=$?
  if [ "$code" != 0 ] && [ -z "$yes" ]; then
    [ -t 0 ] || die "このまま戻すなら --yes を付ける"
    printf 'このまま戻すか [y/N] '
    read -r answer
    case "$answer" in y | Y) ;; *) die "戻さなかった" ;; esac
  fi
  quit "$app"
  [ -z "$now" ] || save "$app"
  place "$old" "$app"
  prune "$want"
  note back "$now" "$want"
  # 本体を、その版で立て直す。口の版が下がるときも替える(--newer-too を知らない版なら、そのまま頼む)
  "$core" shell-setup --current > /dev/null
  "$core" restart-stale-core --newer-too 2>/dev/null || "$core" restart-stale-core || {
    echo "アプリは替えたが、本体を立て直せなかった。アプリを開くと、もう一度試す" >&2
    code=9
  }
  [ -n "$no_open" ] || open "$app"
  echo "$(name_of "$app") にした。戻すなら、もう一度 $apps/back"
  [ "$code" != 9 ] || exit 1
}

app="" yes="" no_open="" want=""
case "${1:-}" in
  check) [ $# = 3 ] || die "使い方: check <新しい版の garenne> <アプリ>"; check "$2" "$3"; exit ;;
  install) [ $# = 3 ] || die "使い方: install <新しいアプリ> <置く場所>"; install_app "$2" "$3"; exit ;;
esac
do_list=""
while [ $# -gt 0 ]; do
  case "$1" in
    --yes) yes=1 ;;
    --no-open) no_open=1 ;;
    --app) shift; app="${1:-}" ;;
    --list) do_list=1 ;;
    -h | --help) sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'; exit ;;
    -*) die "知らない指定: $1(--help で使い方)" ;;
    *) want="$1" ;;
  esac
  shift
done
[ -n "$app" ] || app="$(cat "$apps/where" 2>/dev/null)" || die "アプリの場所が分からない(--app で渡す)"
if [ -n "$do_list" ]; then list; else back "$want"; fi
