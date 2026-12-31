#!/bin/bash
# scripts/app-swap.sh の試し。偽のアプリ(中身は Info.plist と印だけ)と、target/debug の garenne の写しで、置く・戻す・進むを通しで見る。
# 画面は出さない。使っているアプリと、人のデータには触らない(全部、一時のフォルダの中)。macOS だけ。
#
# 使い方: scripts/app-swap-test.sh(先に cargo build)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
swap="$root/scripts/app-swap.sh"
g="$(cd "$(mktemp -d /tmp/gswap.XXXXXX)" && pwd -P)"
chmod 700 "$g"
for v in $(env | sed -n 's/^\(GARENNE_[A-Z_]*\)=.*/\1/p'); do unset "$v"; done
export HOME="$g/home" XDG_DATA_HOME="$g/xdg" XDG_STATE_HOME="$g/state" XDG_CONFIG_HOME="$g/config" GARENNE_DATA_DIR="$g/data" \
  GARENNE_CORE_SOCK="$g/core.sock" GARENNE_SCREEN_SOCK="$g/screen.sock" GARENNE_PTY_SOCK="$g/pty.sock" GARENNE_SWAP_TEST=1 \
  GARENNE_USAGE_POLL_MS=0 GARENNE_NAMES_POLL_MS=0 GARENNE_WINDOWS_POLL_MS=0 GARENNE_REVERTS_POLL_MS=0 GARENNE_PHONE_PORT=0
export SHELL=/bin/zsh
mkdir -p "$g/home" "$g/data" "$g/state/garenne/screen" "$g/config"
chmod 700 "$g/data"
printf 'echo うるさい設定\nsetopt noclobber\nexport FROM_ZSHRC=1\n' > "$g/home/.zshrc"
# 前の版も読める、画面の並びの見本
layout_ok='{"current":"00000000-0000-0000-0000-000000000001","spaces":[{"id":"00000000-0000-0000-0000-000000000001","name":"見本","focused":"00000000-0000-0000-0000-000000000002","root":{"split":{"id":"00000000-0000-0000-0000-000000000003","axis":"horizontal","ratio":0.5,"first":{"leaf":{"_0":{"id":"00000000-0000-0000-0000-000000000002","content":{"shell":{"_0":"terminal-1"}}}}},"second":{"leaf":{"_0":{"id":"00000000-0000-0000-0000-000000000004","content":{"session":{"_0":"claude-x"}}}}}}}}]}'
echo "$layout_ok" > "$XDG_STATE_HOME/garenne/screen/layout.json"

core_pid() { lsof -t "$g/core.sock" 2>/dev/null | head -1; }
finish() {
  local code=$? p
  for p in $(lsof -t "$g/core.sock" "$g/pty.sock" 2>/dev/null | sort -u) $(cat "$g"/*.pid 2>/dev/null); do kill -TERM "$p" 2>/dev/null || true; done
  sleep 1
  [ "$code" = 0 ] && rm -rf "$g" || echo "落ちた。置き場は残してある: $g" >&2
}
trap finish EXIT

n=0
ok() { n=$((n + 1)); echo "ok $1"; }
bad() { echo "BAD $1${2:+: $2}" >&2; exit 1; }
is() { [ "$2" = "$3" ] && ok "$1" || bad "$1" "$2 でなく $3 のはず"; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1" "「$3」が無い: $2" ;; esac; }

# 版ごとの garenne(中身は同じ。場所で見分ける)と、偽のアプリ
make() { # <名前> <版>
  mkdir -p "$g/$1/bin" "$g/$1/Garenne.app/Contents/MacOS"
  cp "$root/target/debug/garenne" "$root/target/debug/garenne-pty" "$g/$1/bin/"
  cat > "$g/$1/Garenne.app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>Garenne</string>
  <key>CFBundleIdentifier</key><string>io.github.shiroinock.garenne.swap-test</string>
  <key>CFBundleVersion</key><string>$2</string>
  <key>GarenneVersion</key><string>見本 $1</string>
  <key>GarenneGARENNE_BIN</key><string>$g/$1/bin/garenne</string>
</dict></plist>
PLIST
  cp /usr/bin/true "$g/$1/Garenne.app/Contents/MacOS/Garenne"
  codesign --force --sign - --timestamp=none "$g/$1/Garenne.app" 2>/dev/null
}
app="$g/home/Applications/Garenne.app"
mkdir -p "$g/home/Applications"
back="$g/data/apps/back"
now() { /usr/libexec/PlistBuddy -c 'Print :GarenneVersion' "$app/Contents/Info.plist"; }
stop_core() {
  kill -TERM "$(core_pid)"
  for _ in $(seq 100); do [ -n "$(core_pid)" ] || break; sleep 0.1; done
}
runs() { ps -o comm= -p "$(core_pid)"; }

make a 20260101.90000
make b 20260101.100000
make c 20260102.80000
make d 20260103.80000
make e 20260104.80000

# はじめて置く:残すものは無い
"$swap" check "$g/a/bin/garenne" "$app" > "$g/out" || bad first-check
has first-check "$(cat "$g/out")" "前のアプリは無い"
"$swap" install "$g/a/Garenne.app" "$app"
is first "$(now)" "見本 a"
"$g/a/bin/garenne" shell-setup --current > /dev/null
"$g/a/bin/garenne" ticket list > /dev/null
is core-a "$(runs)" "$g/a/bin/garenne"

# 持ち手と、その中で動いているもの(エージェントの代わり)は、このあとずっと動き続けるか
"$g/a/bin/garenne-pty" spawn -- /bin/sh -c "echo \$\$ > '$g/agent.pid'; exec sleep 600" > /dev/null
for _ in $(seq 50); do [ -s "$g/agent.pid" ] && break; sleep 0.1; done
agent="$(cat "$g/agent.pid")"
holder="$(lsof -t "$g/pty.sock" | head -1)"

# 替える:前の版が残り、戻せると言う
has check "$("$swap" check "$g/b/bin/garenne" "$app")" "前の版に戻せる"
"$swap" install "$g/b/Garenne.app" "$app"
is second "$(now)" "見本 b"
"$g/b/bin/garenne" shell-setup --current > /dev/null
"$g/b/bin/garenne" restart-stale-core > /dev/null
is core-b "$(runs)" "$g/b/bin/garenne"
is layout "$(cat "$g"/data/apps/20260101.90000-*/layout.json)" "$layout_ok"

# 戻す:アプリも本体も替わる。もう一度で、元の版に戻る(同じ日の 9 時と 10 時を、数として比べる)
out="$("$back" --no-open < /dev/null)" || bad back "$out"
is back "$(now)" "見本 a"
is core-back "$(runs)" "$g/a/bin/garenne"
is mark "$(sed -n 2p "$g/data/current-garenne")" "$g/a/bin/garenne"
"$back" --no-open < /dev/null > /dev/null
is forward "$(now)" "見本 b"
is core-forward "$(runs)" "$g/b/bin/garenne"

# 日と時刻があとでも、先に入れてあった版(別の枝のもの)へは、進むのでなく、戻るとみなす
make x 20260109.80000
make y 20260108.80000
"$swap" install "$g/x/Garenne.app" "$app"
"$swap" install "$g/y/Garenne.app" "$app"
has branch "$("$back" 20260109 --no-open < /dev/null 2>&1)" "前の版に戻せる"
rm -rf "$g"/data/apps/2026010[89].*
"$swap" install "$g/b/Garenne.app" "$app"
rm -rf "$g"/data/apps/2026010[89].*

# 残すのは3つ。いま置いてあるものは数えない
for v in c d e; do "$swap" install "$g/$v/Garenne.app" "$app"; done
is newest "$(now)" "見本 e"
names() { "$back" --list | sed 's/.*見本 //; s/ .*//' | tr '\n' ' '; }
is kept "$(names)" "e d c b "
has list "$("$back" --list)" "  見本 e  ← いま"
"$back" 20260102.80000 --no-open < /dev/null > /dev/null
is named "$(now)" "見本 c"
if "$back" 20250101.1 --no-open < /dev/null > "$g/out" 2>&1; then bad gone; fi
has gone "$(cat "$g/out")" "その版は残っていない"

# 分からないときは、--yes が無ければ替えない
mv "$g/b/bin/garenne" "$g/b/bin/garenne.real"
printf '#!/bin/sh\n[ "$1" = records ] && exit 2\nexec "%s" "$@"\n' "$g/b/bin/garenne.real" > "$g/b/bin/garenne"
chmod 755 "$g/b/bin/garenne"
if "$back" 20260101.100000 --no-open < /dev/null > "$g/out" 2>&1; then bad unsure; fi
has unsure "$(cat "$g/out")" "--yes"
is unsure-stays "$(now)" "見本 c"
"$back" 20260101.100000 --yes --no-open < /dev/null > /dev/null
is unsure-yes "$(now)" "見本 b"
mv "$g/b/bin/garenne.real" "$g/b/bin/garenne"
# 新しい版に進むだけなら、聞かない
out="$("$back" 20260102.80000 --no-open < /dev/null 2>&1)" || bad ahead "$out"
has ahead "$out" "新しい版に進める"
is ahead-now "$(now)" "見本 c"

# --newer-too を知らない版(この仕組みの前のもの)に戻しても、替わったことを確かめる(包みは、Nix と同じ形にする)
mv "$g/b/bin/garenne" "$g/b/bin/.garenne-wrapped"
printf '#!/bin/sh\n[ "$1 $2" = "restart-stale-core --help" ] && exit 0\nexec "%s" "$@"\n' "$g/b/bin/.garenne-wrapped" > "$g/b/bin/garenne"
chmod 755 "$g/b/bin/garenne"
"$back" 20260101.100000 --no-open < /dev/null > "$g/out" 2>&1 || bad flagless "$(cat "$g/out")"
is flagless "$(runs)" "$g/b/bin/.garenne-wrapped"
# 立て直しを頼んでも、黙って何もしない版なら、できたと言わない
"$back" 20260102.80000 --yes --no-open < /dev/null > /dev/null 2>&1
printf '#!/bin/sh\n[ "$1" = restart-stale-core ] && exit 0\nexec "%s" "$@"\n' "$g/b/bin/.garenne-wrapped" > "$g/b/bin/garenne"
if "$back" 20260101.100000 --no-open < /dev/null > "$g/out" 2>&1; then bad silent; fi
has silent "$(cat "$g/out")" "本体を替えなかった"
mv "$g/b/bin/.garenne-wrapped" "$g/b/bin/garenne"
"$back" 20260102.80000 --yes --no-open < /dev/null > /dev/null 2>&1
is flagless-back "$(now)" "見本 c"

# いまの garenne が壊れていても戻せる
rm "$g/c/bin/garenne"
if "$back" --no-open < /dev/null > "$g/out" 2>&1; then bad broken; fi
has broken "$(cat "$g/out")" "いまの版の garenne が無い"
"$back" 20260101.100000 --yes --no-open < /dev/null > /dev/null
is broken-yes "$(now)" "見本 b"
is core-broken "$(runs)" "$g/b/bin/garenne"

# 置いてあるアプリが壊れていても(Info.plist が無くても)動くものに替わり、壊れたものはよけてある。直前の版の本体が無ければ、
# 使ったのがいちばん新しいもの(ここでは、同じ版の、残してあった写し)になる
rm "$app/Contents/Info.plist"
"$back" --yes --no-open < /dev/null > /dev/null 2>&1
is damaged "$(now)" "見本 b"
[ -d "$g/data/apps/unsaved.app" ] && ok damaged-aside || bad damaged-aside

# いちばん古い版に戻してから新しいものを置いても、直前まで使っていた版は残り、`back` で戻る
"$swap" install "$g/b/Garenne.app" "$app"
"$swap" install "$g/e/Garenne.app" "$app"
is used-kept "$(names | cut -c1-4)" "e b "
"$back" --yes --no-open < /dev/null > /dev/null
is used-back "$(now)" "見本 b"

# 版が同じでも、中身の違うものは別に残る(未コミットのまま、2度組み立てたとき)
make b2 20260101.100000
"$swap" install "$g/b2/Garenne.app" "$app"
"$back" --yes --no-open < /dev/null > /dev/null
is same-build "$(now)" "見本 b"

# 本体を残せなくても、戻すのは止めない(store から消えている)
make lost 20260106.80000
/usr/libexec/PlistBuddy -c "Set :GarenneGARENNE_BIN /nix/store/00000000000000000000000000000000-garenne/bin/garenne" "$g/lost/Garenne.app/Contents/Info.plist"
GARENNE_NO_WAY_BACK=1 "$swap" install "$g/lost/Garenne.app" "$app"
"$back" --yes --no-open < /dev/null > /dev/null 2>&1
is lost-core "$(now)" "見本 b"

# 本体が store から消えたアプリの上にも、分かったうえでなら置ける
GARENNE_NO_WAY_BACK=1 "$swap" install "$g/lost/Garenne.app" "$app"
if "$swap" install "$g/b/Garenne.app" "$app" > "$g/out" 2>&1; then bad lost-install; fi
has lost-install "$(cat "$g/out")" "GARENNE_NO_WAY_BACK=1"
GARENNE_NO_WAY_BACK=1 "$swap" install "$g/b/Garenne.app" "$app" 2> /dev/null
is lost-install-yes "$(now)" "見本 b"
case "$(names)" in *lost*) bad lost-not-kept "$(names)" ;; *) ok lost-not-kept ;; esac

# 写せないときは、アプリを閉じる前に終わり、何も替えない
chmod 555 "$g/home/Applications"
if "$back" --yes --no-open < /dev/null > "$g/out" 2>&1; then bad unwritable; fi
chmod 755 "$g/home/Applications"
has unwritable "$(cat "$g/out")" "写せない"
is unwritable-stays "$(now)" "見本 b"

# 閉じないアプリは、--kill が無ければ止めず、何も替えない。場所の終わりに / があってもよい
/bin/bash -c 'trap "" HUP; exec -a "$0" /bin/sleep 300' "$app/Contents/MacOS/Garenne" &
stuck=$!
cat > "$g/ps" <<PS
#!/bin/sh
if [ "\$1" = -axo ] && kill -0 $stuck 2>/dev/null; then echo "$stuck $app/Contents/MacOS/Garenne"; else exec /bin/ps "\$@"; fi
PS
chmod 755 "$g/ps"
sed "s|^PATH=.*|PATH=$g:/usr/bin:/bin:/usr/sbin:/sbin:\$PATH|" "$back" > "$g/back-ps"
if GARENNE_SWAP_WAIT=5 bash "$g/back-ps" --yes --no-open --app "$app/" < /dev/null > "$g/out" 2>&1; then bad stuck; fi
has stuck "$(cat "$g/out")" "--kill"
kill -0 "$stuck" 2>/dev/null && ok stuck-alive || bad stuck-alive
is stuck-stays "$(now)" "見本 b"
# もう一度流しても、また頼んで閉じさせない
if GARENNE_SWAP_WAIT=5 bash "$g/back-ps" --yes --no-open --app "$app" < /dev/null > "$g/out" 2>&1; then bad stuck-again; fi
has stuck-again "$(cat "$g/out")" "前に、閉じるのを断った"
# 人が cmd+Q で1度断られているときも、頼まない
rm -f "$g/data/apps/refused"
echo "$stuck" > "$XDG_STATE_HOME/garenne/screen/quit-stopped"
if GARENNE_SWAP_WAIT=5 bash "$g/back-ps" --yes --no-open --app "$app" < /dev/null > "$g/out" 2>&1; then bad quit-stopped; fi
has quit-stopped "$(cat "$g/out")" "前に、閉じるのを断った"
GARENNE_SWAP_WAIT=5 bash "$g/back-ps" --yes --kill --no-open --app "$app/" < /dev/null > /dev/null 2>&1
kill -0 "$stuck" 2>/dev/null && bad stuck-killed || ok stuck-killed
"$back" 20260101.100000 --yes --no-open < /dev/null > /dev/null 2>&1 || true

# 前に落ちたものの跡があっても流せて、動いているものがあれば断る
echo 1 > "$g/data/apps/lock"
"$swap" install "$g/b/Garenne.app" "$app"
ok stale-lock
/usr/bin/perl -MFcntl=:flock -e 'open(my $f, ">>", $ARGV[0]) or exit 1; flock($f, LOCK_EX) or exit 1; sleep 60' "$g/data/apps/lock" &
holding=$!
sleep 0.5
if "$swap" install "$g/b/Garenne.app" "$app" > "$g/out" 2>&1; then bad live-lock; fi
has live-lock "$(cat "$g/out")" "ほかの入れ替えが動いている"
kill "$holding"
wait "$holding" 2>/dev/null || true

# 名前を替える合間に止まっても、アプリが無くならない
mkdir -p "$g/shim"
# (偽の mv には鍵を渡さない。止めたあとも眠っていて、次の入れ替えが断られるので)
printf '#!/bin/sh\nexec 9>&-\ncase "$1" in *.tmp.*) kill -TERM $PPID; sleep 1 ;; esac\nexec /bin/mv "$@"\n' > "$g/shim/mv"
chmod 755 "$g/shim/mv"
sed "s|^PATH=.*|PATH=$g/shim:/usr/bin:/bin:/usr/sbin:/sbin:\$PATH|" "$back" > "$g/back-cut"
if bash "$g/back-cut" --yes --no-open --app "$app" < /dev/null > /dev/null 2>&1; then bad cut; fi
is cut "$(now)" "見本 b"

# 立て直した本体に、流したシェルの環境を渡さない
CLAUDECODE=1 SECRET_FOR_TEST=1 "$back" --yes --no-open < /dev/null > "$g/out" 2>&1
"$swap" install "$g/b/Garenne.app" "$app"
CLAUDECODE=1 SECRET_FOR_TEST=1 "$back" 20260104 --yes --no-open < /dev/null > /dev/null 2>&1
case "$(ps -E -o command= -p "$(core_pid)")" in *SECRET_FOR_TEST* | *CLAUDECODE*) bad clean-env ;; *) ok clean-env ;; esac
has zshrc "$(ps -E -o command= -p "$(core_pid)")" "FROM_ZSHRC=1"
# 端末から流しても同じ(対話シェルが、端末を取ろうとして止まらない)
"$swap" install "$g/b/Garenne.app" "$app"
script -q /dev/null "$back" 20260104 --yes --no-open > /dev/null 2>&1 < /dev/null
is terminal "$(now)" "見本 e"
has terminal-zshrc "$(ps -E -o command= -p "$(core_pid)")" "FROM_ZSHRC=1"
[ -z "$(find "${TMPDIR:-/tmp}" -maxdepth 1 -name 'garenne-env.*' -newer "$g/home/.zshrc" 2>/dev/null)" ] && ok env-gone || bad env-gone
"$back" 20260101.100000 --yes --no-open < /dev/null > /dev/null 2>&1

# GitHub のリリース(Info.plist に本体の場所が無く、隣に core がある形)を、入れるコマンドで入れる。gh は偽物で、落とすものと答えを
# フォルダから出す
make g 20260107.80000
/usr/libexec/PlistBuddy -c "Delete :GarenneGARENNE_BIN" "$g/g/Garenne.app/Contents/Info.plist"
# 本物のアプリと同じ口(--print-program-path)。版のフォルダを見る
cat > "$g/g/Garenne.app/Contents/MacOS/Garenne" <<'APP'
#!/bin/bash
c="$(dirname "$(dirname "$0")")"
[ "$1" = --print-program-path ] || exit 9
core="$GARENNE_DATA_DIR/apps/20260107.80000-$(cat "$c/Info.plist" "$0" | shasum -a 256 | cut -c1-6)/core/bin/$2"
[ -x "$core" ] && echo "$core"
APP
codesign --force --sign - --timestamp=none "$g/g/Garenne.app" 2>/dev/null
key="20260107.80000-$(cat "$g/g/Garenne.app/Contents/Info.plist" "$g/g/Garenne.app/Contents/MacOS/Garenne" | shasum -a 256 | cut -c1-6)"
ours="$g/data/apps/$key"
rel="$g/rel/garenne-20260107.80000"
mkdir -p "$rel/core/share/garenne" "$rel/core/share/mods" "$g/gh" "$g/fake"
cp -R "$g/g/bin" "$rel/core/bin"
cp "$root/target/debug/garenne-vt" "$rel/core/bin/"
echo 20260107.80000 > "$rel/core/share/garenne/build"
cp -R "$g/g/Garenne.app" "$rel/Garenne.app"
sha=0123456789abcdef0123456789abcdef01234567
pack() { tar -C "$g/rel" -czf "$g/fake/garenne-20260107.80000-01234567-arm64.tar.gz" garenne-20260107.80000; }
pack
echo behind > "$g/fake/state"
echo 0 > "$g/fake/attested"
cat > "$g/gh/gh" <<GH
#!/bin/bash
f="$g/fake"
case "\$1 \$2" in
"api repos/shiroinock/garenne/releases/latest") echo build-20260107.80000 ;;
"api repos/shiroinock/garenne/releases/tags/build-20260107.80000") [ ! -e "\$f/draft" ] || exit 1; echo x ;;
"api repos/shiroinock/garenne/commits/build-20260107.80000") echo $sha ;;
"api repos/shiroinock/garenne/compare/main...$sha") cat "\$f/state" ;;
"release download") while [ "\$1" != --dir ]; do shift; done; cp "\$f"/*.tar.gz "\$2/" ;;
"attestation verify") case "\$*" in *"--source-digest $sha"*) exit "\$(cat "\$f/attested")" ;; *) exit 1 ;; esac ;;
*) echo "知らない頼み: \$*" >&2; exit 1 ;;
esac
GH
chmod 755 "$g/gh/gh"
release() { PATH="$g/gh:$PATH" "$root/scripts/app-release.sh" "${1:-}" "$app"; }
refuses() { # <名前> <わけ>
  if release > "$g/out" 2>&1; then bad "$1"; fi
  has "$1" "$(cat "$g/out")" "$2"
  is "$1-stays" "$(now)" "見本 b"
  [ -z "$(find "$g/data/apps" -maxdepth 1 -name '20260107.*')" ] && ok "$1-nothing" || bad "$1-nothing"
}
echo 1 > "$g/fake/attested"; refuses unattested "作られたと確かめられない"; echo 0 > "$g/fake/attested"
echo diverged > "$g/fake/state"; refuses not-on-main "main に入っていない"; echo behind > "$g/fake/state"
echo 20260106.1 > "$rel/core/share/garenne/build"; pack; refuses other-core "版が違う"
echo 20260107.80000 > "$rel/core/share/garenne/build"
echo x > "$rel/Garenne.app/Contents/余分"; pack; refuses broken-app "署名が合わない"
rm "$rel/Garenne.app/Contents/余分"; pack
# このターミナルだけで置き場を変えていると、Finder から開いたアプリからは見えない
if (unset GARENNE_DATA_DIR; XDG_DATA_HOME="$g/only-here" release) > "$g/out" 2>&1; then bad only-here; fi
has only-here "$(cat "$g/out")" "自分の本体を見つけられない"
touch "$g/fake/draft"; refuses draft "公開されていない版"; rm "$g/fake/draft"
# 入れた形で、自分の本体を見つけられない版(20261231.81122 まで)
cp -R "$rel" "$g/rel-ok"
printf '#!/bin/sh\n[ "$1" = --print-program-path ] && exit 1\nexit 9\n' > "$rel/Garenne.app/Contents/MacOS/Garenne"
codesign --force --sign - --timestamp=none "$rel/Garenne.app" 2>/dev/null; pack; refuses lost-core "自分の本体を見つけられない"
rm -rf "$rel"; mv "$g/rel-ok" "$rel"; pack
# 戻せるか分からないとき(いまの版の garenne が比べられない)も、候補を残さない
mv "$g/b/bin/garenne" "$g/b/bin/garenne.real"
printf '#!/bin/sh\n[ "$1" = records ] && exit 2\nexec "%s" "$@"\n' "$g/b/bin/garenne.real" > "$g/b/bin/garenne"
chmod 755 "$g/b/bin/garenne"
refuses unsure-release "分からない"
mv "$g/b/bin/garenne.real" "$g/b/bin/garenne"
# いまのアプリより古い版は、入れない
make newer 20260108.80000
"$swap" install "$g/newer/Garenne.app" "$app"
if release > "$g/out" 2>&1; then bad older; fi
has older "$(cat "$g/out")" "より古い版"
"$swap" install "$g/b/Garenne.app" "$app"
rm -rf "$g"/data/apps/20260108.*
release > "$g/out" 2>&1 || bad release-install "$(cat "$g/out")"
has release-check "$(cat "$g/out")" "前の版に戻せる"
is release-kept "$(cat "$ours/core/share/garenne/build")" 20260107.80000
[ -z "$(find "$g/home/Applications" -mindepth 1 -maxdepth 1 ! -name Garenne.app)" ] && ok release-alone || bad release-alone
# 置く場所のフォルダが無くても入る
PATH="$g/gh:$PATH" "$root/scripts/app-release.sh" "" "$g/home/無い/Garenne.app" > "$g/out" 2>&1 || bad no-folder "$(cat "$g/out")"
[ -d "$g/home/無い/Garenne.app" ] && ok no-folder || bad no-folder
printf '%s\n' "$app" > "$g/data/apps/where"
# 戻すほうで置いた場所も、覚えている
"$back" 20260107 --yes --no-open --app "$g/home/Applications/ほか.app" < /dev/null > "$g/out" 2>&1 || bad back-place "$(cat "$g/out")"
grep -qxF "$g/home/Applications/ほか.app" "$g/data/apps/places" && ok back-place || bad back-place
rm -rf "$g/home/Applications/ほか.app"
# もう一度入れても、同じ版のフォルダをそのまま使う
release 20260107.80000 > "$g/out" 2>&1 || bad release-again "$(cat "$g/out")"
# アプリが開いたときにすること(本体を決めて、立て直す)で、サーバーと、打つ garenne が、入れた版になる
"$ours/core/bin/garenne" shell-setup --current > /dev/null
"$ours/core/bin/garenne" restart-stale-core > /dev/null
is release-server "$(runs)" "$ours/core/bin/garenne"
is release-cli "$(sed -n 2p "$g/data/current-garenne")" "$ours/core/bin/garenne"
is release-agent "$(ps -o ppid= -p "$agent" | tr -d ' ')" "$holder"
is release "$(now)" "見本 g"
"$back" --no-open < /dev/null > /dev/null 2>&1
is release-back "$(now)" "見本 b"
"$back" --no-open < /dev/null > /dev/null 2>&1
is release-forward "$(now)" "見本 g"
is release-core "$(runs)" "$ours/core/bin/garenne"
# 置き場の途中(上のフォルダ)にリンクがあっても、うまくいったものを、だめだったと言わない
# (本体は、置き場の書き方が違う頼みを受けないので、同じ書き方で立て直してから)
"$back" --no-open < /dev/null > /dev/null 2>&1
ln -s "$g" "$g/link"
stop_core
GARENNE_DATA_DIR="$g/link/data" "$g/b/bin/garenne" ticket list > /dev/null
is linked-from "$(runs)" "$g/b/bin/garenne"
GARENNE_DATA_DIR="$g/link/data" "$g/link/data/apps/back" --no-open < /dev/null > "$g/out" 2>&1 || bad linked "$(cat "$g/out")"
is linked "$(now)" "見本 g"
is linked-core "$(runs)" "$ours/core/bin/garenne"
stop_core
"$ours/core/bin/garenne" ticket list > /dev/null

# 展開したまま、隣の core で使っていたリリースからも、本体ごと残して替え、戻せる
cp -R "$rel" "$g/home/展開"
rm -rf "$ours"
"$swap" install "$g/e/Garenne.app" "$g/home/展開/Garenne.app" 2> "$g/out" || bad beside "$(cat "$g/out")"
[ -x "$ours/core/bin/garenne" ] && ok beside || bad beside
printf '%s\n' "$app" > "$g/data/apps/where"

# 動いているものが使っている版は、数を超えても消さない。使い終われば消える
/bin/bash -c 'exec -a "$0" /bin/sleep 300' "$ours/core/share/mods" > /dev/null &
using=$!
for v in b c d e a; do GARENNE_NO_WAY_BACK=1 "$swap" install "$g/$v/Garenne.app" "$app" 2>/dev/null; done
[ -d "$ours/core" ] && ok used-stays || bad used-stays
kill "$using"
wait "$using" 2>/dev/null || true
core_was="$(core_pid)"
"$g/b/bin/garenne" shell-setup --current > /dev/null
"$g/b/bin/garenne" restart-stale-core > /dev/null 2>&1
[ "$(core_pid)" != "$core_was" ] || bad core-left
# ほかの場所にも置いてあれば、使っていなくても消さない(その本体は、ここにしか無い)。無くなれば消える
"$swap" install "$g/b/Garenne.app" "$app"
[ -x "$ours/core/bin/garenne" ] && ok placed-stays || bad placed-stays
rm -rf "$g/home/無い/Garenne.app" "$g/home/展開/Garenne.app"
"$swap" install "$g/b/Garenne.app" "$app"
[ -d "$ours" ] && bad unused-goes || ok unused-goes

# 並びが壊れていて、それでシェルを止める版(印が無い)なら、聞く
make old 20260101.110000
"$swap" install "$g/old/Garenne.app" "$app"
"$swap" install "$g/b/Garenne.app" "$app"
for broken in '{"spaces":"読めない"}' '{"spaces":[{"id":1,"root":null}]}' "${layout_ok/shell/unknown}"; do
  echo "$broken" > "$XDG_STATE_HOME/garenne/screen/layout.json"
  if "$back" 20260101.110000 --no-open < /dev/null > "$g/out" 2>&1; then bad layout-asks; fi
  has layout-asks "$(cat "$g/out")" "ごと止まる"
done
echo "$layout_ok" > "$XDG_STATE_HOME/garenne/screen/layout.json"
"$back" 20260101.110000 --no-open < /dev/null > /dev/null 2>&1
is layout-ok "$(now)" "見本 old"
"$back" --no-open < /dev/null > /dev/null 2>&1
is layout-back "$(now)" "見本 b"
if GARENNE_STEP_SOCKS=x "$back" --yes --no-open < /dev/null > "$g/out" 2>&1; then bad in-step; fi
has in-step "$(cat "$g/out")" "段の中では戻せない"

# 残してある写しが壊れていても、置いてある正しいものから写し直す
kept_b="$(ls -d "$g"/data/apps/20260101.100000-*/Garenne.app | while read -r k; do [ "$(/usr/libexec/PlistBuddy -c 'Print :GarenneVersion' "$k/Contents/Info.plist")" != "見本 b" ] || echo "$k"; done)"
echo x > "$kept_b/Contents/余分"
codesign --verify "$kept_b" 2>/dev/null && bad recopy-broken || ok recopy-broken
"$back" 20260101.110000 --yes --no-open < /dev/null > /dev/null 2>&1
codesign --verify "$kept_b" && ok recopy || bad recopy
"$back" --yes --no-open < /dev/null > /dev/null 2>&1
is recopy-back "$(now)" "見本 b"

# アプリでない場所は、動かさない
mkdir -p "$g/folder.app/ほかのもの"
for wrong in "$g/home/Applications" "$g/folder.app"; do
  if "$back" --yes --no-open --app "$wrong" < /dev/null > "$g/out" 2>&1; then bad not-app; fi
  if "$swap" install "$g/b/Garenne.app" "$wrong" > "$g/out" 2>&1; then bad not-app; fi
done
[ -d "$g/folder.app/ほかのもの" ] && [ -d "$app" ] && ok not-app || bad not-app

# 本体が落ちていても、動いているセッションが打つ garenne は、戻した版になる
mkdir -p "$g/data/bin/見本"
ln -s "$g/b/bin/garenne" "$g/data/bin/見本/garenne"
stop_core
"$back" 20260101.110000 --yes --no-open < /dev/null > "$g/out" 2>&1 || bad relink "$(cat "$g/out")"
is relink "$(readlink "$g/data/bin/見本/garenne")" "$g/old/bin/garenne"
"$back" --yes --no-open < /dev/null > /dev/null 2>&1

# 固まって答えない本体も、戻すときは替える(終わるのを 45 秒待ってから落とす)
kill -STOP "$(core_pid)"
hung="$(core_pid)"
"$back" 20260101.110000 --yes --no-open < /dev/null > "$g/out" 2>&1 || bad hung "$(cat "$g/out")"
[ "$(core_pid)" != "$hung" ] && ok hung || bad hung
"$back" --yes --no-open < /dev/null > /dev/null 2>&1

# 口の版が新しい本体は、ふつうは止めず、戻すときだけ止める
stop_core
python3 -I - "$g" <<'PY' &
import fcntl, json, os, socket, sys
g = sys.argv[1]
lock = open(g + "/data/core.lock", "a")
fcntl.flock(lock, fcntl.LOCK_EX)
if os.path.exists(g + "/core.sock"): os.unlink(g + "/core.sock")
s = socket.socket(socket.AF_UNIX); s.bind(g + "/core.sock"); os.chmod(g + "/core.sock", 0o600); s.listen(8)
open(g + "/newer.pid", "w").write(str(os.getpid()))
while True:
    c, _ = s.accept()
    try:
        if c.makefile().readline(): c.sendall((json.dumps({"ok": False, "error": "口の版が合わない(本体 99、呼び手 5)"}) + "\n").encode())
    except OSError: pass
    c.close()
PY
for _ in $(seq 50); do [ -f "$g/newer.pid" ] && break; sleep 0.1; done
"$g/b/bin/garenne" restart-stale-core > /dev/null
kill -0 "$(cat "$g/newer.pid")" 2>/dev/null && ok newer-stays || bad newer-stays
# 替えられなかったのに、黙って 0 で終わらない(今の garenne の印が、ほかの版を指しているとき)
if "$g/a/bin/garenne" restart-stale-core --newer-too > "$g/out" 2>&1; then bad declined; fi
has declined "$(cat "$g/out")" "本体を替えなかった"
"$g/b/bin/garenne" restart-stale-core --newer-too > /dev/null
is newer-replaced "$(runs)" "$g/b/bin/garenne"

is agent-alive "$(ps -o ppid= -p "$agent" | tr -d ' ')" "$holder"
has agent-listed "$("$g/a/bin/garenne-pty" list)" '"id"'

# 本体が Nix の store にあれば、残した版と一緒に根を残し、古い版を消すと根も消える
if core="$(command -v nix-store > /dev/null && mkdir -p "$g/garenne/bin" && printf '#!/bin/sh\n' > "$g/garenne/bin/garenne" && chmod 755 "$g/garenne/bin/garenne" && nix-store --add "$g/garenne")"; then
  make f 20260105.80000
  /usr/libexec/PlistBuddy -c "Set :GarenneGARENNE_BIN $core/bin/garenne" "$g/f/Garenne.app/Contents/Info.plist"
  GARENNE_NO_WAY_BACK=1 "$swap" install "$g/f/Garenne.app" "$app"
  GARENNE_NO_WAY_BACK=1 "$swap" install "$g/e/Garenne.app" "$app"
  is root "$(readlink "$g"/data/apps/20260105.80000-*/core)" "$core"
  has root-known "$(nix-store --query --roots "$core")" "/20260105.80000-"
fi

echo "done $n"
