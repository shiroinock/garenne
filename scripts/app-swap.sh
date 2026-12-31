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
#   app-swap.sh install-release <展開したフォルダ> <置く場所>   GitHub のリリース(Garenne.app と core)を、版のフォルダに入れてから、置く
#                        (出所は確かめない。確かめてから呼ぶのは scripts/app-release.sh)
#
# 動いているエージェントは、持ち手の中で動き続ける(持ち手は替えない)。画面は閉じて開き直し、本体は立て直す。
set -euo pipefail
caller_path="$PATH"
PATH="/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

# 本体(crates/garenne の data_dir)と同じに、絶対でない XDG_DATA_HOME は使わず、絶対でない GARENNE_DATA_DIR は、いまのフォルダから読む
case "${XDG_DATA_HOME:-}" in /*) data="$XDG_DATA_HOME/garenne" ;; *) data="$HOME/.local/share/garenne" ;; esac
case "${GARENNE_DATA_DIR:-}" in "") ;; /*) data="$GARENNE_DATA_DIR" ;; *) data="$PWD/$GARENNE_DATA_DIR" ;; esac
apps="$data/apps"
screen="${XDG_STATE_HOME:-$HOME/.local/state}/garenne/screen"
layout="$screen/layout.json"
# 残す数(いま置いてあるものは数えない)
keep=3
app="" yes="" no_open="" want="" kill_it="" do_list=""

die() { echo "$*" >&2; exit 1; }
# プロセスの番号と、立った時刻(番号は使い回されるので。言葉と時間帯で書き方が変わらないようにする)
born() { echo "$1 $(LC_ALL=C TZ=UTC ps -o lstart= -p "$1" 2>/dev/null || true)"; }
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

# そのアプリの本体。Info.plist に無ければ(リリースで配るもの)、アプリと同じ順に、隣の core(版が同じときだけ)か、自分の版のフォルダの core
core_of() {
  local key beside
  plist "$1" GarenneGARENNE_BIN && return
  beside="$(dirname "$1")/core"
  if [ -d "$1" ] && [ -f "$beside/share/garenne/build" ] && [ "$(cat "$beside/share/garenne/build")" = "$(plist "$1" CFBundleVersion)" ]; then
    echo "$beside/bin/garenne"
    return
  fi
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

# 終わるとき:作りかけを片付け、アプリを閉じたまま途中で止まったなら、開き直す
closed="" env_file="" fresh=""
finish() {
  # 入れるのをやめた版を、残してある版に数えさせない
  if [ -n "$fresh" ] && [ "$(key_of "$app" || true)" != "$(basename "$fresh")" ]; then rm -rf "${fresh:?}"; fi
  # 環境には鍵が入っていることがあるので、残さない
  [ -z "$env_file" ] || rm -f "$env_file"
  if [ -n "$app" ]; then
    # 名前を替える合間に止まったなら、元のものを戻す
    if [ ! -e "$app" ] && [ -e "$app.old.$$" ]; then mv "$app.old.$$" "$app"; fi
    rm -rf "$app.tmp.$$"
  fi
  if [ -n "$closed" ] && [ -z "$no_open" ] && [ -e "$app" ]; then
    echo "途中で止まったので、アプリを開き直す" >&2
    clean /usr/bin/open "$app" || true
  fi
}

# 入れ替えが2つ重ならないようにする。鍵は fd 9 のファイルにかけるので、どう終わっても、終われば外れる。残り続けるもの(本体・アプリ・
# ログインシェルが立てるもの)を立てるときは、fd 9 を渡さない
lock() {
  (umask 077; mkdir -p "$apps")
  chmod 700 "$apps"
  exec 9>> "$apps/lock"
  /usr/bin/perl -MFcntl=:flock -e 'open(my $f, ">>&=", 9) or exit 1; exit(flock($f, LOCK_EX | LOCK_NB) ? 0 : 1)' ||
    die "ほかの入れ替えが動いている(PID $(cat "$apps/lock" 2>/dev/null))"
  trap finish EXIT
  echo $$ > "$apps/lock"
}

# いまの版の garenne $1 が書いた記録を、これから使う版の garenne $2 が読めるか。わけを出し、終了コードで返す。$3 が --ahead なら、
# $2 は新しい版
compare() {
  local code=0
  if [ ! -x "$1" ]; then
    echo "前の版に戻せるか、分からない"
    echo "- いまの版の garenne が無い: ${1:-(アプリから読めない)}"
    return 3
  fi
  # shellcheck disable=SC2086
  "$1" records --compare "$2" ${3:-} 2>/dev/null || code=$?
  # --ahead を知らない版(終了コード 2)は、向きを言わずに比べる
  if [ "$code" = 2 ] && [ -n "${3:-}" ]; then
    code=0
    "$1" records --compare "$2" 2>/dev/null || code=$?
  fi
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

# 画面の並びを、GarenneKeepsShells の無い版が読めるか。1か所でも読めないと、その版は全体を読まない(app/Sources/Garenne/Panes.swift の
# Saved と、同じ形を見る)
layout_reads() {
  # shellcheck disable=SC2016
  /usr/bin/perl -MJSON::PP -e '
    local $/;
    open my $f, "<", $ARGV[0] or exit 1;
    my $d = eval { decode_json(<$f>) };
    sub hash { ref $_[0] eq "HASH" }
    sub text { defined $_[0] && !ref $_[0] }
    sub uuid { text($_[0]) && $_[0] =~ /^[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}$/ }
    sub node {
      my $n = shift;
      return 0 unless hash($n) && keys %$n == 1;
      if (hash($n->{leaf})) {
        my $p = $n->{leaf}{_0};
        return 0 unless hash($p) && uuid($p->{id}) && hash($p->{content}) && keys %{$p->{content}} == 1;
        my ($kind) = keys %{$p->{content}};
        return $kind =~ /^(shell|session)$/ && hash($p->{content}{$kind}) && text($p->{content}{$kind}{_0});
      }
      my $s = $n->{split};
      return hash($s) && uuid($s->{id}) && text($s->{axis}) && $s->{axis} =~ /^(horizontal|vertical)$/
        && text($s->{ratio}) && $s->{ratio} =~ /^[-+0-9.eE]+$/ && node($s->{first}) && node($s->{second});
    }
    exit 1 unless hash($d) && uuid($d->{current}) && ref $d->{spaces} eq "ARRAY";
    for (@{$d->{spaces}}) { exit 1 unless hash($_) && uuid($_->{id}) && text($_->{name}) && uuid($_->{focused}) && node($_->{root}) }
    if (defined $d->{detached}) {
      exit 1 unless ref $d->{detached} eq "ARRAY";
      text($_) or exit 1 for @{$d->{detached}};
    }' "$1" 2>/dev/null
}

# アプリ $1(印は $2)を残す。もうあれば、使った順だけを新しくする。残せなければ 1
save() {
  local app="$1" dir="$apps/$2" tmp="$apps/.new.$$" core new=""
  # 残してある写しが壊れていて、いまのものが正しければ、写し直す
  if [ ! -d "$dir/Garenne.app" ] || { ! codesign --verify "$dir/Garenne.app" 2>/dev/null && codesign --verify "$app" 2>/dev/null; }; then
    rm -rf "$tmp"
    mkdir -p "$tmp" "$dir" || return 1
    # APFS なら、中身を写さずに済む(-c)。使えなければ、ふつうに写す
    if ! cp -Rc "$app" "$tmp/Garenne.app" 2>/dev/null; then
      rm -rf "$tmp/Garenne.app"
      cp -R "$app" "$tmp/Garenne.app" || return 1
    fi
    # 本体(core)が先にあることがあるので、フォルダごとは替えない
    if [ -d "$dir/Garenne.app" ]; then rm -rf "$dir/Garenne.app"; else new=1; fi
    mv "$tmp/Garenne.app" "$dir/Garenne.app" || return 1
    rm -rf "$tmp"
  fi
  { wc -l < "$apps/log.jsonl" 2>/dev/null || echo 0; } | tr -d ' ' > "$dir/used"
  # 本体も、store の掃除で消えないように根を残す(前に作り損ねていれば、作り直す)
  core="$(core_of "$app" || true)"
  case "$core" in
    /nix/store/*)
      core="/nix/store/$(printf '%s' "${core#/nix/store/}" | cut -d/ -f1)"
      if [ "$(readlink "$dir/core" 2>/dev/null)" != "$core" ] && ! nix_store --realise "$core" --add-root "$dir/core" > /dev/null; then
        echo "本体を残せない(store の根を作れない): $core" >&2
        # 本体の無い写しを残すと、戻せる版を押し出す
        [ -z "$new" ] || rm -rf "$dir"
        return 1
      fi
      ;;
    # 展開したまま、隣の core で使っていたリリース。隣は次の版で替わりうるので、本体も版のフォルダに残す
    "$(dirname "$app")/core/bin/garenne")
      if [ ! -e "$dir/core" ]; then
        rm -rf "$tmp"
        mkdir -p "$tmp"
        if ! cp -R "$(dirname "$app")/core" "$tmp/core" || ! mv "$tmp/core" "$dir/core"; then
          rm -rf "$tmp"
          # 本体の無い写しは残さない
          [ -z "$new" ] || rm -rf "$dir"
          return 1
        fi
        rm -rf "$tmp"
      fi
      ;;
  esac
}

# その版を、動いているものが使っているか:本体や持ち手そのものと、エージェントが立つときに渡された部品(mod など)の場所。
# 持ち手は会話を落とさないために替えないので、何版も前のものが動いていることがある
in_use() {
  local core
  # 置き場の途中にリンクがあると、書き方が揃わないので、版のフォルダから下で見る
  if grep -qF "/apps/$1/" <<< "$running"; then return 0; fi
  core="$(readlink "$apps/$1/core" 2>/dev/null || true)"
  [ -n "$core" ] && grep -qF "$core/" <<< "$running"
}

# 版 $1 で使っていた画面の並びを写しておく(前の版が、新しい版の書いた並びを読めないとき、人が手で戻せるように)。アプリは終わるときに
# 並びを書き出すので、閉じたあとで写す
keep_layout() { [ ! -d "$apps/$1" ] || cp "$layout" "$apps/$1/layout.json" 2>/dev/null || true; }

# 使ったのが古いものから消し、`keep` 個だけ残す。$1 は、いま置いてある版(数えず、消さない)
prune() {
  local n=0 k p running placed=" "
  # ほかの場所に置いてあるアプリの版も、消さない(リリースの本体は、版のフォルダにしか無い)
  while IFS= read -r p; do [ ! -d "$p" ] || placed+="$(key_of "$p" || true) "; done < <(cat "$apps/places" 2>/dev/null)
  # 見られなければ、消さない
  # (2つを一緒に頼むと、実行ファイルの場所が 16 文字で切られるので、別に頼む)
  running="$(ps -axww -o comm= && ps -axww -o command=)" && [ -n "$running" ] || return 0
  for k in $(kept); do
    [ "$k" != "$1" ] || continue
    case "$placed" in *" $k "*) continue ;; esac
    # 本体が無くなった版には戻せないので、数えずに片付ける
    if [ ! -x "$(core_of "$apps/$k/Garenne.app" || true)" ]; then
      in_use "$k" || rm -rf "${apps:?}/$k"
      continue
    fi
    n=$((n + 1))
    if [ "$n" -gt "$keep" ] && ! in_use "$k"; then rm -rf "${apps:?}/$k"; fi
  done
}

# アプリ $1 の写しを、$2 の隣に作っておく(置くときは名前を替えるだけで済み、途中で止まっても、前のアプリを壊さない)
stage() {
  rm -rf "$2.tmp.$$" "$2.old.$$"
  cp -Rc "$1" "$2.tmp.$$" 2>/dev/null && return
  rm -rf "$2.tmp.$$"
  cp -R "$1" "$2.tmp.$$" || { rm -rf "$2.tmp.$$"; die "写せない(空きか、書ける場所かを見る): $2"; }
}

# 作っておいた写しを $1 に置く。$2 があれば、置いてあったものは残せていないので、よけておく
place() {
  local tmp="$1.tmp.$$" old="$1.old.$$"
  if [ -e "$1" ]; then mv "$1" "$old" || { rm -rf "$tmp"; die "置いてあるアプリを動かせない: $1"; }; fi
  mv "$tmp" "$1" || { [ ! -e "$old" ] || mv "$old" "$1"; die "置けない: $1"; }
  grep -qxF -- "$1" "$apps/places" 2>/dev/null || printf '%s\n' "$1" >> "$apps/places"
  if [ -n "${2:-}" ] && [ -e "$old" ]; then
    rm -rf "$apps/unsaved.app"
    if mv "$old" "$apps/unsaved.app"; then
      echo "残せなかったアプリは、$apps/unsaved.app によけた" >&2
    else
      # 残っているのはこれだけなので、消さない
      rm -rf "$apps/unsaved.app"
      echo "残せなかったアプリは、$old に置いたまま" >&2
    fi
  else
    rm -rf "$old"
  fi
  # LaunchServices に、書き換えた Info.plist を読み直させる。lsregister は PATH に無く、macOS のこの場所にしか無い
  if [ -z "${GARENNE_SWAP_TEST:-}" ]; then
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$1" || true
  fi
}

pids() {
  local real
  real="$(cd "$(dirname "$1")" 2>/dev/null && pwd -P)/$(basename "$1")"
  ps -axo pid=,comm= | awk -v a="$1/Contents/MacOS/Garenne" -v b="$real/Contents/MacOS/Garenne" '{ p = $1; sub(/^ *[0-9]+ +/, ""); if ($0 == a || $0 == b) print p }'
}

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
  local pid mark
  for pid in $(pids "$1"); do
    # 1度断ったアプリは、2度目の頼みでは、送れていない答えがあっても閉じる(applicationShouldTerminate)ので、もう頼まない
    mark="$(born "$pid")"
    # (人が cmd+Q で1度断られているときは、アプリが quit-stopped に自分の番号を書いている)
    if [ -z "$kill_it" ] && { [ "$(cat "$apps/refused" 2>/dev/null)" = "$mark" ] || [ "$(cat "$screen/quit-stopped" 2>/dev/null)" = "$pid" ]; }; then
      die "前に、閉じるのを断ったアプリが動いたまま(PID $pid)。画面で、送れていない答えを片付けてから自分で終えて(cmd+Q)、もう一度流す。答えを捨ててよければ --kill。まだ何も替えていない"
    fi
    if [ -n "${GARENNE_SWAP_TEST:-}" ]; then
      kill -HUP "$pid" 2>/dev/null || true
    else
      osascript -l JavaScript -e "ObjC.import('AppKit'); const a = \$.NSRunningApplication.runningApplicationWithProcessIdentifier($pid); a.isNil() ? false : a.terminate" > /dev/null 2>&1 || true
    fi
    gone "$pid" "${GARENNE_SWAP_WAIT:-200}" && continue
    printf '%s\n' "$mark" > "$apps/refused"
    [ -n "$kill_it" ] || die "アプリが閉じない(PID $pid)。送れていない答えが画面に出ていないか見て、片付けたら自分で終えて(cmd+Q)流し直す。固まっているだけなら --kill を付ける。まだ何も替えていない"
    kill -TERM "$pid" 2>/dev/null || true
    gone "$pid" 50 || kill -KILL "$pid" 2>/dev/null || true
    gone "$pid" 50 || die "アプリを止められない(PID $pid)。まだ何も替えていない"
  done
}

# ログインシェルの環境を login に読む。Finder から開いたアプリが、本体を立てるときと同じ(app/Sources/Garenne/LoginEnvironment.swift):
# `.zshrc` なども読む対話のシェルで5秒、だめなら対話でないもので2秒まで。ターミナルとシェルの名残は引かない。このシェルの環境
# (エージェントの印や鍵、この台本の PATH)は渡さない
login=()
login_env() {
  local sh="${SHELL:-/bin/zsh}" out base=() v how got=""
  env_file="$(mktemp "${TMPDIR:-/tmp}/garenne-env.XXXXXX")"
  out="$env_file"
  for v in HOME USER LOGNAME TMPDIR LANG SSH_AUTH_SOCK; do [ -z "${!v:-}" ] || base+=("$v=${!v}"); done
  base+=("SHELL=$sh" PATH=/usr/bin:/bin:/usr/sbin:/sbin)
  for how in "5 -l -i" "2 -l"; do
    : > "$out"
    # 端末から切り離して立てる(つながったままだと、対話シェルが端末を取ろうとして止まる)。シェルの設定が止まったら、立てた子ごと
    # 止める(対話シェルは SIGTERM を無視する)。シェルの設定が何か出しても混ざらないように、印のあいだだけを読む
    # shellcheck disable=SC2016,SC2086
    if env -i "${base[@]}" /usr/bin/perl -MPOSIX=setsid -e '
      my ($file, $wait, @run) = @ARGV;
      my $pid = fork() // exit 1;
      if (!$pid) { setsid(); open STDIN, "<", "/dev/null"; open STDOUT, ">", $file; open STDERR, ">", "/dev/null"; exec @run; exit 127 }
      # 時間切れでは、ファイルを消さない(次に作り直すと、ほかの人も読めるファイルになる)
      $SIG{$_} = sub { kill "KILL", -$pid; unlink $file if $_[0] ne "ALRM"; exit 1 } for qw(ALRM INT TERM HUP);
      alarm $wait;
      waitpid $pid, 0;
      alarm 0;
      exit 1 if $? != 0;
      open my $in, "<", $file or exit 1;
      local $/;
      my $all = <$in>;
      my ($env) = $all =~ /.*__GARENNE_LOGIN_ENV__(.*?)__GARENNE_LOGIN_ENV_END__/s or exit 1;
      exit 1 if $env !~ /(?:^|\0)PATH=/;
      open my $to, ">", $file or exit 1;
      print $to $env;
      close $to or exit 1' "$out" ${how%% *} "$sh" ${how#* } -c "printf '\\n__GARENNE_LOGIN_ENV__'; /usr/bin/env -0; printf '__GARENNE_LOGIN_ENV_END__'" 9>&-; then
      got=1
      break
    fi
    : > "$out"
  done
  login=("${base[@]}")
  if [ -z "$got" ]; then
    echo "ログインシェルの環境を読めなかった。いまの PATH で本体を立てる" >&2
    login+=("PATH=$caller_path")
  fi
  while IFS= read -r -d '' v; do
    case "$v" in
      TERM=* | TERM_PROGRAM=* | TERM_PROGRAM_VERSION=* | TERM_SESSION_ID=* | COLORTERM=* | SHLVL=* | PWD=* | OLDPWD=* | GPG_TTY=* | TTY=* | SSH_TTY=*) ;;
      _* | GARENNE_* | STARSHIP_* | P9K_*) ;;
      *) login+=("$v") ;;
    esac
  done < "$out"
  rm -f "$out"
  [ "${1:-}" != as-finder ] || return 0
  # 置き場とソケットは、この台本が見ているものにそろえる(ふつうは、どれも無い)
  for v in XDG_DATA_HOME XDG_STATE_HOME XDG_CONFIG_HOME XDG_RUNTIME_DIR GARENNE_DATA_DIR GARENNE_CORE_SOCK GARENNE_SCREEN_SOCK \
    GARENNE_PTY_SOCK GARENNE_USAGE_POLL_MS GARENNE_NAMES_POLL_MS GARENNE_WINDOWS_POLL_MS GARENNE_REVERTS_POLL_MS GARENNE_PHONE_PORT; do
    [ -z "${!v:-}" ] || login+=("$v=${!v}")
  done
}
clean() { env -i "${login[@]}" "$@" 9>&-; }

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

# $1 は、アプリを置く場所か。そこにあるものは丸ごと動かすので、フォルダを渡されたら(~/Applications など)断る
place_for_app() {
  case "$1" in */?*.app) ;; *) die "アプリの場所でない(Garenne.app まで書く): $1" ;; esac
  if [ -e "$1" ] && [ ! -d "$1/Contents" ]; then die "そこにあるのは、アプリでない: $1"; fi
}

# 展開したリリース $1 を、版のフォルダに入れる。できた写しの場所を released に置く。同じものがもうあれば、触らない(動いている本体が
# 使っているかもしれない)
released=""
keep_release() {
  local from="$1/Garenne.app" key dir tmp="$apps/.new.$$" f a b got v finder
  if [ ! -d "$from/Contents" ] || [ ! -d "$1/core" ]; then die "リリースを展開したフォルダでない(Garenne.app と core が要る): $1"; fi
  ! plist "$from" GarenneGARENNE_BIN > /dev/null || die "リリースのアプリでない(本体の場所が書いてある): $from"
  key="$(key_of "$from")" || die "アプリの版が読めない: $from"
  [ "$(cat "$1/core/share/garenne/build" 2>/dev/null)" = "$(plist "$from" CFBundleVersion)" ] || die "アプリと本体の版が違う: $1"
  codesign --verify "$from" 2>/dev/null || die "アプリの署名が合わない: $from"
  for f in garenne garenne-pty garenne-vt; do
    codesign --verify "$1/core/bin/$f" 2>/dev/null || die "本体の署名が合わない: $1/core/bin/$f"
  done
  # いまのアプリより古い版は、新しい版の書いた記録を読めないことがある。向きの違う確かめが要るので、ここでは入れない
  if [ -e "$app" ] && [ -z "${GARENNE_NO_WAY_BACK:-}" ]; then
    a="$(plist "$from" CFBundleVersion)" b="$(plist "$app" CFBundleVersion || true)"
    if [ "$a" != "$b" ] && [ "$(printf '%s\n%s\n' "$a" "$b" | sort -t. -k1,1n -k2,2n | tail -1)" = "$b" ]; then
      die "いまのアプリ($b)より古い版($a)なので、入れない。前に使っていた版に戻すなら $apps/back"
    fi
    check "$1/core/bin/garenne" "$app" >&2 || die "置かない。分かったうえで替えるなら GARENNE_NO_WAY_BACK=1"
  fi
  dir="$apps/$key"
  [ -e "$dir" ] || fresh="$dir"
  rm -rf "$tmp"
  (umask 077; mkdir -p "$tmp" "$dir")
  for f in core Garenne.app; do
    if [ -e "$dir/$f" ]; then
      diff -r "$1/$f" "$dir/$f" > /dev/null 2>&1 || die "同じ版の、中身の違うものが、もう入っている: $dir/$f"
      continue
    fi
    cp -Rc "$1/$f" "$tmp/$f" 2>/dev/null || { rm -rf "${tmp:?}/$f"; cp -R "$1/$f" "$tmp/$f"; } || { rm -rf "$tmp"; die "写せない: $dir"; }
    mv "$tmp/$f" "$dir/$f" || { rm -rf "$tmp"; die "置けない: $dir/$f"; }
  done
  # 替える前に、この Mac で本体が動くかと、入れた形(隣に core が無い)で Finder から開いたアプリが、この本体を見つけるかを見る。
  # この口の無い版を動かすと、ふつうに画面が立つので、先に中身で確かめる
  "$dir/core/bin/garenne" --version > /dev/null || die "この Mac で、その版の本体が動かない。まだ何も替えていない"
  # 置き場を変える設定は、アプリと同じに、ログインシェルから読む(このターミナルだけのものは、アプリには見えない)
  login_env as-finder
  finder=("HOME=$HOME" PATH=/usr/bin:/bin)
  for v in "${login[@]}"; do case "$v" in XDG_DATA_HOME=*) finder+=("$v") ;; esac; done
  if [ -n "${GARENNE_SWAP_TEST:-}" ] && [ -n "${GARENNE_DATA_DIR:-}" ]; then finder+=("GARENNE_DATA_DIR=$data"); fi
  mkdir "$tmp/probe"
  cp -Rc "$dir/Garenne.app" "$tmp/probe/Garenne.app" 2>/dev/null || cp -R "$dir/Garenne.app" "$tmp/probe/Garenne.app"
  got=""
  if grep -aqF -- '--print-program-path' "$tmp/probe/Garenne.app/Contents/MacOS/Garenne"; then
    got="$(env -i "${finder[@]}" "$tmp/probe/Garenne.app/Contents/MacOS/Garenne" --print-program-path garenne 2>/dev/null || true)"
  fi
  rm -rf "$tmp"
  if [ -z "$got" ] || ! [ "$got" -ef "$dir/core/bin/garenne" ]; then
    die "この版のアプリは、入れた形では自分の本体を見つけられない(20261231.81122 までの版か、データの置き場を、このターミナルだけか GARENNE_DATA_DIR で変えている)。まだ何も替えていない"
  fi
  { wc -l < "$apps/log.jsonl" 2>/dev/null || echo 0; } | tr -d ' ' > "$dir/used"
  released="$dir/Garenne.app"
}

install_app() { # <新しいアプリ> <置く場所>。先に lock を取る
  local from="" unsaved=""
  if [ -e "$2" ]; then
    # 組み立てているあいだに、ほかの入れ替えで、置いてあるものが替わっていることがあるので、実際に替えるもので見る
    if [ -z "${GARENNE_NO_WAY_BACK:-}" ]; then
      check "$(core_of "$1" || true)" "$2" >&2 || die "置かない。分かったうえで替えるなら GARENNE_NO_WAY_BACK=1"
    fi
    if from="$(key_of "$2")"; then
      # 本体がもう store に無いアプリは、残しようがない。分かったうえで替えるなら、よけて進む
      if ! save "$2" "$from"; then
        [ -n "${GARENNE_NO_WAY_BACK:-}" ] || die "いまのアプリを残せないので、置かない(残せないまま替えるなら GARENNE_NO_WAY_BACK=1)"
        unsaved=1
      fi
    else
      from=""
      unsaved=1
    fi
  fi
  stage "$1" "$2"
  [ -z "$from" ] || keep_layout "$from"
  place "$2" "$unsaved"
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

# 版 $1 は、$2 のあとに入れたものか(日と時刻も、入れ替えの記録の順も、あと)。そうなら、$1 はもう $2 の書いたものの上で動いたことが
# ある。日と時刻だけでは決めない(別の枝の版は、あとに作っても、$2 の書くものを知らないことがある)
later() {
  local a="${1%-*}" b="${2%-*}"
  [ "$a" != "$b" ] && [ "$(printf '%s\n%s\n' "$a" "$b" | sort -t. -k1,1n -k2,2n | tail -1)" = "$a" ] || return 1
  awk -v a="\"$1\"" -v b="\"$2\"" '
    !sb && index($0, b) { sb = NR }
    !sa && index($0, "\"did\":\"install\"") && index($0, "\"to\":" a) { sa = NR }
    END { exit !(sa && sb && sb <= sa) }' "$apps/log.jsonl" 2>/dev/null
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
    # 本体が無くなった版と、壊れた写しは選ばない(指されたときは、そう言う)
    if [ "$k" != "$2" ] && [ -x "$(core_of "$apps/$k/Garenne.app" || true)" ] && codesign --verify "$apps/$k/Garenne.app" 2>/dev/null; then
      echo "$k"
      return
    fi
  done
}

back() {
  local want now old core cur code=0 answer unsaved="" failed="" more=() ports
  # ワークフローの段の中で立てた本体は、段が終わると一緒に止められる(ふつうの立て直しも、段の中では断る)
  [ -z "${GARENNE_STEP_SOCKS:-}" ] || die "ワークフローの段の中では戻せない。段の外のターミナルで流す"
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
  cur="$(core_of "$app" || true)"
  local ahead=""
  if [ -n "$now" ] && later "$want" "$now"; then ahead=--ahead; fi
  compare "$cur" "$core" $ahead || code=$?
  # 口の版が下がるときも、本体を替える。--newer-too を知らない版(口の版 5 まで)は、自分より新しい本体を止められない
  case "$("$core" restart-stale-core --help 2>/dev/null)" in
    *--newer-too*) more=(--newer-too) ;;
    *)
      ports="$("$cur" records 2>/dev/null | sed -n 's/^{"core":\([0-9]*\),.*/\1/p')" || ports=""
      [ "${ports:-5}" -le 5 ] || die "この版には戻せない:いまの本体を止める口を、まだ持っていない(口の版 $ports)。まだ何も替えていない"
      ;;
  esac
  # 並びが読めないとシェルを全部片付ける版(GarenneKeepsShells の印の無いもの)に、読めない並びを渡さない
  if [ -e "$layout" ] && ! plist "$old" GarenneKeepsShells > /dev/null && ! layout_reads "$layout"; then
    echo "画面の並び($layout)が壊れていて、その版で開くと、ターミナルのシェルが、中で動いているエージェントごと止まる"
    code=4
  fi
  # 残せないものがあれば、戻ってこられないので、替える前に言う(壊れているアプリは、残しようがない)
  if [ -e "$app" ]; then
    if [ -z "$now" ]; then
      unsaved=1
    elif ! save "$app" "$now"; then
      unsaved=1
      echo "いまのアプリを残せない。戻すと、この版にはもう戻れない"
      code=4
    fi
  fi
  if [ "$code" != 0 ] && [ -z "$yes" ]; then
    [ -t 0 ] || die "このまま戻すなら --yes を付ける"
    printf 'このまま戻すか [y/N] '
    read -r answer
    case "$answer" in y | Y) ;; *) die "戻さなかった" ;; esac
  fi
  login_env
  stage "$old" "$app"
  quit "$app"
  closed=1
  [ -z "$now" ] || keep_layout "$now"
  place "$app" "$unsaved"
  note back "$now" "$want"
  prune "$want"
  # 本体を、その版で立て直す
  clean "$core" shell-setup --current > /dev/null || failed=1
  clean "$core" restart-stale-core ${more[@]+"${more[@]}"} || failed=1
  # 印を書き替えられないと、どの確かめも、いままでの本体を正しいものとみなす(印は、Nix の包みの中身を指すことがあるので、
  # フォルダで比べる)
  if [ "$(dirname "$(sed -n 2p "$data/current-garenne" 2>/dev/null)")" != "$(cd "$(dirname "$core")" && pwd -P)" ]; then
    echo "どれが今の garenne かを、書き替えられなかった: $data/current-garenne" >&2
    failed=1
  fi
  # --newer-too を知らない版は、替えなかったときも黙って 0 で終わるので、替わったかを、いままでの版に見てもらう
  if [ -z "${more[*]-}" ]; then
    case "$("$cur" restart-stale-core --help 2>/dev/null)" in
      *--newer-too*) clean "$cur" restart-stale-core --newer-too || failed=1 ;;
      *) echo "本体がその版に替わったかは、確かめられない(garenne doctor の「本体」で見る)" >&2 ;;
    esac
  fi
  # その版の garenne が、いま動いている本体と話せるか
  [ -n "$failed" ] || clean "$core" sessions > /dev/null || failed=1
  if [ -n "$failed" ]; then
    echo "アプリは $(name_of "$app") に替えたが、本体を立て直せなかった(わけは上)。もう一度試すなら: $core restart-stale-core ${more[*]-}" >&2
  fi
  closed=""
  [ -n "$no_open" ] || clean /usr/bin/open "$app"
  [ -z "$failed" ] || exit 1
  if [ -n "$unsaved" ]; then
    echo "$(name_of "$app") にした(前のアプリは残せなかったので、もう一度流しても、それには戻らない)"
  else
    echo "$(name_of "$app") にした。元に戻すなら、もう一度流す"
  fi
}

# 終わりの / を落とし、絶対の場所にする
absolute() {
  local p="$1"
  while [ "${p%/}" != "$p" ]; do p="${p%/}"; done
  case "$p" in /*) echo "$p" ;; *) echo "$PWD/$p" ;; esac
}

case "${1:-}" in
  check)
    [ $# = 3 ] || die "使い方: check <新しい版の garenne> <アプリ>"
    check "$2" "$(absolute "$3")"
    exit
    ;;
  install)
    [ $# = 3 ] || die "使い方: install <新しいアプリ> <置く場所>"
    no_open=1
    app="$(absolute "$3")"
    place_for_app "$app"
    lock
    install_app "$(absolute "$2")" "$app"
    exit
    ;;
  install-release)
    [ $# = 3 ] || die "使い方: install-release <展開したフォルダ> <置く場所>"
    no_open=1
    app="$(absolute "$3")"
    place_for_app "$app"
    lock
    keep_release "$(absolute "$2")"
    install_app "$released" "$app"
    fresh=""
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
place_for_app "$app"
if [ -n "$do_list" ]; then list; else back "$want"; fi
