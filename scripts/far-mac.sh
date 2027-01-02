#!/bin/bash
# 別の Mac を、garenne の検査専用に用意する。その Mac で、管理者のユーザーが自分で実行する(docs/setup/far.md)
#
#   bash far-mac.sh <公開鍵のファイル> [--clean-slots] [--clean-nix]   用意する。何度実行しても同じ結果になる
#   bash far-mac.sh --undo                                            用意したときに変えたものを戻す
#
# 変える前に、変えるものの一覧を出して聞く。変える前の値は ~/garenne-far-setup に残す。秘密は読まず、書かない。sudo のパスワードは、
# sudo が直に聞く。
#
# テストでは FAR_MAC_ROOT を付ける。システムのコマンドとファイルは、全部その下のものだけを使う(無ければ失敗し、本物には届かない)。
set -euo pipefail
# 変数は、すぐあとに日本語が続くと、macOS の bash 3.2 が名前の続きと読むので、いつも波括弧で囲む
umask 022
# 管理者の環境変数でだけ flakes が有効だと、sudo で動かすときに効かない
unset NIX_CONFIG NIX_CONF_DIR

R="${FAR_MAC_ROOT:-}"
who=check
real_name="garenne check"
nix_version=2.35.6
# https://releases.nixos.org/nix/nix-<版>/install の SHA-256。中の書庫の SHA-256 は、この install が確かめる
nix_sha=6f7bf206efb54cd4941fb274930dbc74fdfc16fcb06757ef261c8d7d69cfd60e
nix="${R}/nix/var/nix/profiles/default/bin/nix"
nix_remove=https://nix.dev/manual/nix/latest/installation/uninstall
nix_conf="${R}/etc/nix/nix.conf"
# 戻すときに、この行だけを見分けられるように、終わりに書いたものの名前を付ける(nix.conf では、# から後ろは読まれない)
nix_line='extra-experimental-features = nix-command flakes # far-mac.sh'
sshd_conf="${R}/etc/ssh/sshd_config.d/000-garenne.conf"
# 検査で送られたコードは ${who} として動くので、${who} が書き換えられる ~/.ssh には置かない
keys="${R}/etc/ssh/garenne-check.keys"
home="${R}/Users/${who}"
# 受けるコマンドも、検査のユーザーが差し替えられない場所に入れる
profile="${R}/nix/var/nix/profiles/garenne"
garenne="${profile}/bin/garenne"
source=github:shiroinock/garenne
kept="${HOME}/garenne-far-setup"

die() { echo "far-mac: $*" >&2; exit 1; }
say() { printf '\n== %s\n' "$*"; }
root() { "${R}/usr/bin/sudo" "$@"; }
# 途中で止まっても、半分だけ書いたファイルが読まれないように、脇に書いてから置き換える(sshd_config.d の中は、何でも読まれる)
put() {
  root "${R}/usr/bin/tee" "${keys}.far-mac-new" >/dev/null
  root "${R}/bin/chmod" 644 "${keys}.far-mac-new"
  root "${R}/bin/mv" -f "${keys}.far-mac-new" "$1"
}
ask() {
  local a
  printf '%s [y/N] ' "$1"
  read -r a || a=
  [ "${a}" = y ] || [ "${a}" = Y ]
}
# 変えたことの記録。同じものは1度だけ
note() { grep -qxF "$1" "${kept}/changed" 2>/dev/null || echo "$1" >> "${kept}/changed"; }
changed() { grep -qxF "$1" "${kept}/changed" 2>/dev/null; }
forget() {
  [ -e "${kept}/changed" ] || return 0
  # 1行も残らないと、grep は 1 で終わる。ほかの失敗(ディスクが一杯、など)では、記録を書き換えない
  grep -vxF "$1" "${kept}/changed" > "${kept}/changed.new" || [ $? = 1 ] || die "記録を書けない: ${kept}/changed"
  mv "${kept}/changed.new" "${kept}/changed"
  # 次に用意して戻すときに、古い値に戻さないように
  rm -f "${kept}/$1.before" "${kept}/$1.written" "${kept}/$1.id"
}

# 上書きする前の中身 $2 が、前にこのスクリプトが書いたものでなければ、日時を付けて残す
save_edit() {
  [ -n "$2" ] && ! same "${kept}/$1.written" "$2" || return 0
  local to
  to="${kept}/$1.$(date +%Y%m%d-%H%M%S)"
  (umask 077 && printf '%s\n' "$2" > "${to}")
  echo "いまの中身を ${to} に残した"
}

# $2 を、このスクリプトが作ったか。記録 $1 は作り終えてから付けるので、そのあいだに止まったものは、書こうとした中身と比べる。
# 記録があっても、あとで人が作り直したものは自分のものにしないように、中の目印も見る
wrote() {
  case "$1" in
    garenne) { changed garenne || changed adding; } && grep -qF "${source}" "$2/manifest.json" 2>/dev/null ;;
    *)
      changed "$1" || { [ -s "${kept}/$1.written" ] && same "$2" "$(cat "${kept}/$1.written")"; } || return 1
      if [ "$1" = key ]; then grep -q ' garenne-check$' "$2" 2>/dev/null; else grep -qF scripts/far-mac.sh "$2" 2>/dev/null; fi
      ;;
  esac
}
# $2 が、このスクリプトの作ったもので、リンクに替わっていないか、まだ無いか
mine() {
  [ -e "$2" ] || [ -L "$2" ] || return 0
  wrote "$1" "$2" && { [ "$1" = garenne ] || [ ! -L "$2" ]; } ||
    die "$2 が、もうある。このスクリプトが作ったものでないので、書き換えない。要らなければ、ほかの場所に移してから、もう一度実行する"
}

has_user() { "${R}/usr/bin/id" -u "${who}" >/dev/null 2>&1; }
# ユーザーを見分ける番号。消して作り直すと、同じ名前でも変わる
user_id() { "${R}/usr/bin/dscl" . -read "/Users/${who}" GeneratedUID | awk '{print $2}'; }
# いまいる検査のユーザーが、このスクリプトの作ったものか
ours() {
  local id
  has_user && changed user || return 1
  id="$(user_id)"
  [ -n "${id}" ] || die "ユーザー ${who} の番号を調べられない。もう一度実行する"
  same "${kept}/user.id" "${id}"
}
# 作ったすぐあとに止まって、番号を残せなかったもの
half_made() {
  has_user && changed making && ! changed user || return 1
  # 空白のある名前は、次の行に出る
  [ "$("${R}/usr/bin/dscl" . -read "/Users/${who}" RealName | tr '\n' ' ' | awk '{$1 = ""; sub(/^ +/, ""); sub(/ +$/, ""); print}')" = "${real_name}" ]
}
own_user() {
  user_id > "${kept}/user.id"
  note user
  forget making
}
is_admin() {
  local rc=0
  "${R}/usr/sbin/dseditgroup" -o checkmember -m "${who}" admin >/dev/null 2>&1 || rc=$?
  # 67 は「入っていない」。ほかは、調べられなかった
  case "${rc}" in 0) ;; 67) return 1 ;; *) die "ユーザー ${who} が管理者かを調べられない(dseditgroup が ${rc})。もう一度実行する" ;; esac
}
remote_login() {
  local rc=0
  "${R}/bin/launchctl" print system/com.openssh.sshd >/dev/null 2>&1 || rc=$?
  # 113 は「登録が無い」(切)。ほかは、調べられなかった
  case "${rc}" in 0) ;; 113) return 1 ;; *) die "リモートログインが入っているかを調べられない(launchctl が ${rc})。もう一度実行する" ;; esac
}
# 電源ごとの、スリープまでの分。`AC 10` の形で、あるものだけ
sleeps() {
  "${R}/usr/bin/pmset" -g custom | awk '/^Battery Power/{p="Battery"} /^AC Power/{p="AC"} /^UPS Power/{p="UPS"} $1=="sleep"{print p, $2}'
}
awake() {
  local now
  now="$(sleeps)" && [ -n "${now}" ] || die "スリープの設定を読めない。もう一度実行する"
  [ -z "$(printf '%s\n' "${now}" | awk '$2 != 0')" ]
}
# スリープしない値にする前の値。前に用意したときから 0 のままの電源は、そのとき残した値を使う
sleeps_before() {
  local power minutes old now
  now="$(sleeps)" && [ -n "${now}" ] || die "スリープの設定を読めない。もう一度実行する"
  while read -r power minutes; do
    if [ "${minutes}" = 0 ] && [ -e "${kept}/sleep.before" ]; then
      old="$(awk -v p="${power}" '$1 == p {print $2}' "${kept}/sleep.before")"
      minutes="${old:-0}"
    fi
    echo "${power} ${minutes}"
  done <<< "${now}"
  # いまつながっていない電源の値も、落とさない
  [ -e "${kept}/sleep.before" ] || return 0
  while read -r power minutes; do
    printf '%s\n' "${now}" | grep -q "^${power} " || echo "${power} ${minutes}"
  done < "${kept}/sleep.before"
}
# 入っていて、前の回のインストールが途中で止まったものでもない
nix_ok() {
  [ -x "${nix}" ] || return 1
  ! changed nix || changed nix-done || nix_runs
}
nix_runs() { "${nix}" --extra-experimental-features nix-command store info --store daemon >/dev/null 2>&1; }
# nix profile add があるのは、2.30 から
nix_new() {
  local major minor
  IFS=. read -r major minor _ <<< "$("${nix}" --version | awk '{print $NF}')"
  [ "${major}" -gt 2 ] || { [ "${major}" = 2 ] && [ "${minor}" -ge 30 ]; }
}
# いま有効な設定で見る(nix.conf がリンクでも、ほかの書き方でも分かるように)。管理者の個人の設定は読まない
flakes() {
  [ -x "${nix}" ] || return 1
  # nix-command が有効でなければ、これ自体が失敗する
  case " $(NIX_USER_CONF_FILES=/dev/null "${nix}" config show experimental-features 2>/dev/null || true) " in
    *" flakes "*) ;;
    *) return 1 ;;
  esac
}
restart_nix() {
  root "${R}/bin/launchctl" kickstart -k system/org.nixos.nix-daemon || echo "Nix を起動し直せなかった。済んだら、この Mac を再起動する"
}
# 条件付きの設定(Match)は、下の確かめ(sshd -T)に出てこないので、あれば進めない
check_match() {
  local f
  for f in "${R}/etc/ssh/sshd_config" "${R}"/etc/ssh/sshd_config.d/*; do
    [ -e "${f}" ] || continue
    [ -r "${f}" ] || die "読めないので、SSH の設定を確かめられない: ${f}"
    ! grep -qiE '^[[:space:]]*Match[[:space:]=]' "${f}" ||
      die "${f} に、条件付きの設定(Match)がある。${who} のほかのユーザーも入れるかを、このスクリプトでは確かめられない。見直して外してから、もう一度実行する"
    ! grep -iE '^[[:space:]]*Include[[:space:]=]' "${f}" | grep -qvE '^[[:space:]]*[A-Za-z]+[[:space:]]+/etc/ssh/sshd_config\.d/\*(\.conf)?[[:space:]]*$' ||
      die "${f} が、ほかの場所の設定を読んでいる(Include)。その中までは確かめられないので、見直して外してから、もう一度実行する"
  done
}
# ほかのファイルの設定と合わせて、思ったとおりに効くか。$1 は、確かめる設定のファイル
check_sshd() {
  local all see="/etc/ssh/sshd_config と sshd_config.d を見直す"
  check_match
  root "${R}/usr/sbin/sshd" -t -f "$1" || die "sshd の設定に誤りがある。上のエラーを直してから、もう一度実行する(戻すなら ${kept}/undo.sh)"
  all="$(root "${R}/usr/sbin/sshd" -T -f "$1")"
  has() { printf '%s\n' "${all}" | awk -v names=" $1 " 'index(names, " " $1 " ")' | sort -u; }
  [ "$(has allowusers)" = "allowusers ${who}" ] || die "${who} のほかにも、SSH で入れるユーザーが設定されている。AllowUsers がほかに無いか、${see}"
  [ -z "$(has "denyusers allowgroups denygroups")" ] ||
    die "ほかの設定(DenyUsers・AllowGroups・DenyGroups)で、${who} が SSH で入れないことがある。${see}"
  [ "$(has "passwordauthentication kbdinteractiveauthentication" | awk '{print $2}' | sort -u)" = no ] ||
    die "ほかの設定で、パスワードでも SSH で入れるようになっている。${see}"
  # 鍵のほかの方法や、ほかの場所の鍵で入ると、実行できるコマンドの制限が付かない
  [ "$(has "authenticationmethods authorizedkeysfile authorizedkeyscommand trustedusercakeys pubkeyauthentication forcecommand chrootdirectory")" = "$(
    printf '%s\n' "authenticationmethods publickey" "authorizedkeyscommand none" "authorizedkeysfile ${keys}" "chrootdirectory none" "forcecommand none" "pubkeyauthentication yes" "trustedusercakeys none"
  )" ] || die "ほかの設定で、${keys} の鍵のほかでも SSH で入れるか、鍵に書いたコマンドが動かないようになっている。${see}"
}
# $1 を ${sshd_conf} に書いたあとと同じ中身を、1つにまとめて出す。いまの ${sshd_conf} は読まない
try_text() {
  local line f dir="${R}/etc/ssh/sshd_config.d" name="${sshd_conf##*/}"
  while IFS= read -r line || [ -n "${line}" ]; do
    if ! printf '%s\n' "${line}" | grep -qiE '^[[:space:]]*Include[[:space:]]'; then
      printf '%s\n' "${line}"
      continue
    fi
    { ls "${dir}"; echo "${name}"; } | LC_ALL=C sort -u | while IFS= read -r f; do
      case "${line}" in *.conf*) case "${f}" in *.conf) ;; *) continue ;; esac ;; esac
      if [ "${f}" = "${name}" ]; then cat "$1"; else cat "${dir}/${f}"; fi
      echo
    done
  done < "${R}/etc/ssh/sshd_config"
}
host_key() { [ -e "${R}/etc/ssh/ssh_host_ed25519_key.pub" ]; }
sshd_text() {
  echo "# garenne の検査用。scripts/far-mac.sh が書いた"
  echo "PasswordAuthentication no"
  echo "KbdInteractiveAuthentication no"
  echo "AllowUsers ${who}"
  echo "PubkeyAuthentication yes"
  echo "AuthenticationMethods publickey"
  echo "AuthorizedKeysFile ${keys}"
  echo "AuthorizedKeysCommand none"
  echo "TrustedUserCAKeys none"
  echo "ForceCommand none"
  echo "ChrootDirectory none"
}
key_text() {
  local args=""
  [ "${clean_slots}" = 0 ] || args="${args} --clean-slots"
  [ "${clean_nix}" = 0 ] || args="${args} --clean-nix ${nix}"
  echo "restrict,from=\"100.64.0.0/10,fd7a:115c:a1e0::/48\",command=\"${garenne} far serve${args}\" ${key} garenne-check"
}

# いまの中身が、書きたいものと同じか
same() { [ "$(cat "$1" 2>/dev/null || true)" = "$2" ]; }
setup() {
  [ -f "${pub}" ] || die "公開鍵のファイルが無い: ${pub}"
  ! grep -q 'PRIVATE KEY' "${pub}" || die "秘密鍵のファイルを渡している。.pub のほうを渡す"
  [ "$(grep -c . "${pub}")" = 1 ] || die "公開鍵は1行だけのファイルにする: ${pub}"
  key="$(awk 'NF {print $1, $2}' "${pub}")"
  printf '%s\n' "${key}" | grep -qE '^ssh-ed25519 [A-Za-z0-9+/]{68}$' || die "ed25519 の公開鍵でない: ${pub}"
  "${R}/usr/bin/ssh-keygen" -lf "${pub}" >/dev/null 2>&1 || die "公開鍵として読めない: ${pub}"
  # 前からいる人のユーザーを、検査用に変えない(鍵や入れたものを、元に戻せなくなる)
  if has_user && ! ours && ! half_made; then
    die "ユーザー ${who} が、もういる。このスクリプトが作ったものでないので、使わない。要らなければ「システム設定」→「ユーザとグループ」で消してから、もう一度実行する"
  fi
  has_user || [ ! -e "${home}" ] || die "ユーザー ${who} はいないのに、${home} が残っている。要らなければ消してから、もう一度実行する"
  # 検査のユーザーを作るあいだや、設定を書いたときに、ほかの人の SSH に影響しないように
  if [ ! -e "${sshd_conf}" ] && remote_login; then
    die "リモートログインが入っている。「システム設定」→「一般」→「共有」で切ってから、もう一度実行する(済んだら、また入れる)"
  fi
  check_match
  ! nix_ok || nix_new || die "入っている Nix が古い(2.30 より前)。新しくしてから、もう一度実行する"
  if has_user && is_admin; then die "ユーザー ${who} が管理者になっている。「通常」に変えてから、もう一度実行する"; fi
  # 人が作ったものは、書き換えない(戻すときに、消してよいものだけにする)
  mine sshd "${sshd_conf}"
  mine key "${keys}"
  mine garenne "${profile}"
  if [ -x "${nix}" ] && ! nix_ok; then
    die "前の回に、Nix のインストールが途中で止まっている。公式の手順で消してから、もう一度実行する: ${nix_remove}"
  fi
  # 検査のユーザーが読めないと、flakes が有効にならない
  [ ! -e "${nix_conf}" ] || [ -n "$(find -L "${nix_conf}" -perm -004)" ] ||
    die "${nix_conf} を、検査のユーザーが読めない。だれでも読めるようにしてから、もう一度実行する(トークンが書いてあるなら、先に、root だけが読める別のファイルへ移して !include で読む)"
  if [ -L "${nix_conf}" ] && ! flakes; then
    die "${nix_conf} がリンクになっている(nix-darwin など)。その設定のほうで flakes を有効にしてから実行する"
  fi

  echo "この Mac を、garenne の検査専用に用意する。いま足りないもの:"
  local todo=0
  plan() { todo=$((todo + 1)); echo "  ${todo}. $*"; }
  has_user || plan "「通常」のユーザー ${who} を作る(パスワードは、次に聞かれたときに決める)"
  "${R}/usr/bin/xcode-select" -p >/dev/null 2>&1 || plan "コマンドラインツールを入れる(git が入る。Apple のウィンドウが出る)"
  nix_ok || plan "Nix ${nix_version} を入れる(公式のインストーラー。/nix と、ビルド用のユーザーができる)"
  flakes || plan "${nix_conf} に「${nix_line}」を足し、Nix を起動し直す"
  awake || plan "この Mac をスリープさせない(いまの値:$(sleeps | tr '\n' ' '))"
  same "${sshd_conf}" "$(sshd_text)" || plan "SSH で入れるのを ${who} だけにし、パスワードでは入れなくする(${sshd_conf})"
  host_key || plan "SSH のホストの鍵を作る(リモートログインを初めて入れるときに macOS が作るものと同じ)"
  [ -e "${garenne}" ] || plan "garenne を、管理者の場所(${profile})に入れる(GitHub から取ってビルドするので、時間がかかる)"
  plan "この Mac を使う相手の公開鍵を、${keys} にこの1行だけ書く(もう同じなら、何もしない):"
  echo "       $(key_text)"
  echo "  検査のファイルは、${who} のホームに入る。"
  echo "  済むと、リモートログインを入れても、${who} のほかのユーザーは SSH で入れない。"
  echo "変える前の値は ${kept} に残す。"
  ask "進める?" || die "何も変えずに終わった"

  mkdir -p "${kept}"
  chmod 700 "${kept}"
  cp "$0" "${kept}/far-mac.sh.new" || die "戻すためのスクリプトを残せない。何も変えていない"
  mv "${kept}/far-mac.sh.new" "${kept}/far-mac.sh"
  printf '#!/bin/bash\nexec bash "$(dirname "$0")/far-mac.sh" --undo\n' > "${kept}/undo.sh"
  chmod 755 "${kept}/undo.sh"
  # 変える前の値は、初めの1回だけ残す(やり直したときに、変えたあとの値で上書きしない)。戻したら消す
  if [ ! -e "${kept}/before.txt" ]; then
    {
      date
      "${R}/usr/bin/pmset" -g custom
    } > "${kept}/before.txt.new"
    mv "${kept}/before.txt.new" "${kept}/before.txt"
  fi

  # 手で消してあれば、そのあとに人が作ったものを自分のものと間違えないように、記録も消す
  [ -e "${sshd_conf}" ] || forget sshd
  [ -e "${keys}" ] || forget key
  [ -e "${profile}" ] || [ -L "${profile}" ] || forget garenne

  # SSH を絞ってから、ユーザーを作る(途中で止まっても、${who} がパスワードで入れるまま残らないように)
  # 鍵が無いと、設定が正しくても sshd の確かめが失敗する
  host_key || root "${R}/usr/bin/ssh-keygen" -A
  if ! same "${sshd_conf}" "$(sshd_text)"; then
    say "SSH で入れるのを、鍵を持つ ${who} だけにする"
    # ほかの設定とぶつかるなら、書き換える前に止まる
    sshd_text > "${kept}/sshd.new"
    try_text "${kept}/sshd.new" > "${kept}/sshd.try"
    check_sshd "${kept}/sshd.try"
    save_edit sshd "$(cat "${sshd_conf}" 2>/dev/null || true)"
    cp "${kept}/sshd.new" "${kept}/sshd.written"
    put "${sshd_conf}" < "${kept}/sshd.new"
    rm -f "${kept}/sshd.new" "${kept}/sshd.try"
  fi
  note sshd
  # あとからほかの設定が足されていることもあるので、書き換えなくても見る
  check_sshd "${R}/etc/ssh/sshd_config"

  # /bin/sh にするのは、macOS の標準の zsh だと、受けるコマンドより先に、${who} が書き換えられる ~/.zshenv を読むため
  if ! has_user; then
    say "ユーザー ${who} を作る。新しいユーザーのパスワードを決めて打つ"
    # 手で消したあとに作り直すなら、前のユーザーの記録は使わない
    forget user
    note making
    root "${R}/usr/sbin/sysadminctl" -addUser "${who}" -fullName "${real_name}" -shell /bin/sh -password - || true
    has_user || forget making
    has_user || die "ユーザー ${who} ができていない"
    # 人が作った同じ名前のユーザーを、あとで自分のものと間違えないように、番号を残す
    own_user
    ! is_admin || die "ユーザー ${who} が管理者になっている"
  fi
  if half_made; then own_user; fi
  ours || die "ユーザー ${who} が、聞いているあいだに作られた。このスクリプトが作ったものでないので、使わない"
  [ "$("${R}/usr/bin/dscl" . -read "/Users/${who}" UserShell | awk '{print $2}')" = /bin/sh ] ||
    die "ユーザー ${who} のログインシェルが /bin/sh でない(作っている途中で止まったか、あとで変わった)。${kept}/undo.sh で消してから、もう一度実行する"
  root "${R}/usr/sbin/createhomedir" -c -u "${who}" >/dev/null

  if ! "${R}/usr/bin/xcode-select" -p >/dev/null 2>&1; then
    say "コマンドラインツールを入れる。出てきたウィンドウで「インストール」を押す"
    note clt
    "${R}/usr/bin/xcode-select" --install || true
    until "${R}/usr/bin/xcode-select" -p >/dev/null 2>&1; do
      ask "インストールが終わった?" || die "終わってから、もう一度実行する"
    done
  fi

  if ! nix_ok; then
    say "Nix ${nix_version} を入れる"
    local tmp
    tmp="$(mktemp -d)"
    "${R}/usr/bin/curl" -fsSL -o "${tmp}/install" "https://releases.nixos.org/nix/nix-${nix_version}/install"
    [ "$("${R}/usr/bin/shasum" -a 256 < "${tmp}/install" | cut -d' ' -f1)" = "${nix_sha}" ] || die "Nix のインストーラーの SHA-256 が違う。実行していない"
    forget nix-done
    note nix
    "${R}/bin/sh" "${tmp}/install" --daemon --yes
    rm -rf "${tmp}"
    [ -x "${nix}" ] || die "Nix が入っていない"
    note nix-done
  fi

  if ! flakes; then
    say "Nix の flakes を有効にする"
    note nix-conf
    # 終わりに改行の無いファイルでも、前の行につながらないように
    { [ -z "$(tail -c 1 "${nix_conf}")" ] || echo; echo "${nix_line}"; } | root "${R}/usr/bin/tee" -a "${nix_conf}" >/dev/null
    restart_nix
  fi

  if ! awake; then
    say "スリープさせない"
    # 前に用意したあとで人が変えていれば、その値に戻す
    sleeps_before > "${kept}/sleep.before.new"
    mv "${kept}/sleep.before.new" "${kept}/sleep.before"
    note sleep
    root "${R}/usr/bin/pmset" -a sleep 0
  fi

  if [ ! -e "${garenne}" ]; then
    say "garenne を入れる"
    note adding
    # 名前を付けないと、別のコマンド(設計のモデルの検査)が入る
    root -H "${nix}" profile add --profile "${profile}" --refresh "${source}#garenne" < /dev/null
    [ -x "${garenne}" ] || die "garenne が入っていない: ${garenne}"
  fi
  note garenne
  forget adding

  local line
  line="$(key_text)"
  if ! same "${keys}" "${line}"; then
    say "この Mac を使う相手の公開鍵を書く"
    save_edit key "$(cat "${keys}" 2>/dev/null || true)"
    printf '%s\n' "${line}" > "${kept}/key.written"
    printf '%s\n' "${line}" | put "${keys}"
  fi
  note key
  finish
}

finish() {
  say "手ですること"
  if remote_login; then
    echo "  「システム設定」→「一般」→「共有」→「リモートログイン」の ⓘ で、アクセスを許可するユーザーに ${who} があるかを確かめる。無ければ足す。"
  else
    echo "  「システム設定」→「一般」→「共有」→「リモートログイン」を入にし、ⓘ で、アクセスを許可するユーザーに ${who} を足す。"
  fi
  if grep -qE '^[[:space:]]*(extra-)?(min|max)-free[[:space:]]*=' "${nix_conf}"; then
    echo "  ${nix_conf} の min-free と max-free の行を消して、この Mac を再起動する(検査の途中で Nix が片付けを始めないように)。"
  fi
  echo "  あとで garenne を新しくするときは、管理者のユーザーで次を実行する:"
  echo "    (cd / && sudo -H ${nix} profile upgrade --profile ${profile} --refresh garenne)"
  say "メインエージェントに送るもの(秘密は入っていない)"
  "${R}/usr/bin/ssh-keygen" -lf "${R}/etc/ssh/ssh_host_ed25519_key.pub"
  "${R}/bin/df" -h /
  echo
  echo "用意が済んだ。戻すときは ${kept}/undo.sh"
}

undo() {
  [ -s "${kept}/changed" ] || wrote sshd "${sshd_conf}" || die "戻すものの記録が無い: ${kept}/changed"
  # 設定を先に消すと、手で切るまでのあいだ、だれでもパスワードで SSH に入れるようになる
  if wrote sshd "${sshd_conf}" && remote_login; then
    die "先に「システム設定」→「一般」→「共有」→「リモートログイン」を切ってから、もう一度実行する。まだ何も戻していない"
  fi
  echo "このスクリプトが変えたものを戻す:"
  if wrote key "${keys}"; then echo "  - ${keys} を消す(この Mac に検査を送れなくなる)"; fi
  if wrote sshd "${sshd_conf}"; then echo "  - ${sshd_conf} を消す(${who} のほかのユーザーも、パスワードでも、SSH で入れるように戻る)"; fi
  if changed sleep; then echo "  - スリープまでの時間を前の値に戻す($(tr '\n' ' ' < "${kept}/sleep.before"))"; fi
  if changed nix-conf; then echo "  - ${nix_conf} から「${nix_line}」を消す"; fi
  if wrote garenne "${profile}"; then echo "  - ${profile} を、あとから足したパッケージも含めて消す"; fi
  if ours || half_made; then echo "  - ユーザー ${who} と、そのホームを消す(別に、もう一度聞く)"; fi
  ask "進める?" || die "何も戻さずに終わった"

  if half_made; then own_user; else forget making; fi
  # 手で消したあとの記録。同じ名前の別のユーザーがいても、触らない
  if changed user && ! ours; then forget user; fi
  if ours; then
    if ask "ユーザー ${who} と、そのホーム(${home})を消す? 動いている検査も止める。元に戻せない"; then
      # リモートログインを切っても、始まっていた検査は動き続ける
      local try
      for try in 1 2 3 4 5; do
        "${R}/usr/bin/pgrep" -u "${who}" >/dev/null || break
        [ "${try}" != 5 ] || die "ユーザー ${who} のプロセスを止められない。この Mac を再起動してから、もう一度実行する"
        root "${R}/usr/bin/pkill" -KILL -u "${who}" || true
        sleep 1
      done
      root "${R}/usr/sbin/sysadminctl" -deleteUser "${who}"
      ! has_user || die "ユーザー ${who} を消せていない。「システム設定」→「ユーザとグループ」で消す"
      forget user
      [ ! -e "${home}" ] || echo "${home} が残った。「sudo rm -rf ${home}」で消す"
    fi
  fi
  if wrote key "${keys}"; then
    save_edit key "$(cat "${keys}" 2>/dev/null || true)"
    root "${R}/bin/rm" -f "${keys}"
    forget key
  fi
  if wrote sshd "${sshd_conf}"; then
    save_edit sshd "$(cat "${sshd_conf}" 2>/dev/null || true)"
    root "${R}/bin/rm" -f "${sshd_conf}"
    forget sshd
  fi
  if changed sleep; then
    local power minutes now gone=""
    now="$(sleeps)" || die "スリープの設定を読めない。もう一度実行する"
    while read -r power minutes; do
      case "$(printf '%s\n' "${now}" | awk -v p="${power}" '$1 == p {print $2}')" in
        0) ;;
        "") gone="${gone} ${power}"; continue ;;
        *) continue ;; # 用意したあとで人が変えた電源は、そのままにする
      esac
      case "${power}" in
        AC) root "${R}/usr/bin/pmset" -c sleep "${minutes}" < /dev/null ;;
        UPS) root "${R}/usr/bin/pmset" -u sleep "${minutes}" < /dev/null ;;
        Battery) root "${R}/usr/bin/pmset" -b sleep "${minutes}" < /dev/null ;;
      esac
    done < "${kept}/sleep.before"
    if [ -z "${gone}" ]; then
      forget sleep
    else
      echo "いまつながっていない電源(${gone# })のスリープは、戻していない。つないでから、もう一度実行する"
    fi
  fi
  if changed nix-conf; then
    if [ -L "${nix_conf}" ]; then
      echo "${nix_conf} がリンクに替わっている(nix-darwin など)ので、触らない。足した行が要らなければ、その設定のほうで消す"
    elif [ -e "${nix_conf}" ]; then
      # その場で、足した行だけを消す(トークンが書いてあることもあるので、前の中身を残さない)
      root "${R}/usr/bin/sed" -i '' "/^${nix_line}\$/d" "${nix_conf}"
      restart_nix
    fi
    forget nix-conf
  fi
  if wrote garenne "${profile}"; then
    # 世代のリンク(garenne-1-link)だけ。garenne-dev のような、ほかの名前のものは消さない
    local link number links=()
    for link in "${profile}"-*-link; do
      number="${link#"${profile}"-}"
      case "${number%-link}" in "" | *[!0-9]*) ;; *) links+=("${link}") ;; esac
    done
    root "${R}/bin/rm" -f "${profile}" ${links[@]+"${links[@]}"}
    forget garenne
  fi
  forget adding
  # まだ記録があるのは、人が作り直したもの
  local name at
  for name in sshd key garenne; do
    case "${name}" in sshd) at="${sshd_conf}" ;; key) at="${keys}" ;; *) at="${profile}" ;; esac
    if changed "${name}" && { [ -e "${at}" ] || [ -L "${at}" ]; }; then
      echo "${at} は、このスクリプトの書いたものから替わっているので、消していない"
    fi
    forget "${name}"
  done
  say "手ですること"
  if changed nix; then echo "  Nix を消すなら、公式の手順で消す: ${nix_remove}"; fi
  if changed clt; then echo "  コマンドラインツールを消すなら、ほかで使っていないことを確かめて「sudo rm -rf /Library/Developer/CommandLineTools」(Apple の説明: https://developer.apple.com/library/archive/technotes/tn2339/_index.html)。"; fi
  if ours; then echo "  ユーザー ${who} と、そのホームは残っている。リモートログインを入れると、パスワードで SSH に入れる。"; fi
  echo "  Xcode を入れていて、もう要らなければ、手で消す。"
  echo "  SSH のホストの鍵(/etc/ssh/ssh_host_*)は、macOS が作るものと同じなので、残す。"
  echo "  Tailscale のタグと設定は、管理画面で戻す。"
  rm -f "${kept}/before.txt"
}

pub=""
clean_slots=0
clean_nix=0
mode=setup
for a in "$@"; do
  case "${a}" in
    --undo) mode=undo ;;
    --clean-slots) clean_slots=1 ;;
    --clean-nix) clean_nix=1 ;;
    -*) die "知らない指定: ${a}" ;;
    *) [ -z "${pub}" ] || die "公開鍵のファイルは1つだけ"; pub="${a}" ;;
  esac
done
[ "$("${R}/usr/bin/uname")" = Darwin ] || die "macOS で実行する"
[ "$("${R}/usr/bin/id" -u)" != 0 ] || die "sudo を付けずに、管理者のユーザーで実行する"
if [ "${mode}" = undo ]; then
  undo
else
  [ -n "${pub}" ] || die "使い方: bash far-mac.sh <公開鍵のファイル> [--clean-slots] [--clean-nix]"
  setup
fi
