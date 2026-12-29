#!/usr/bin/env bash
# iPhone のアプリを、組み立てて試す。Xcode と iOS の SDK が要るので、Nix の検査にも CI にも入らない。手元の Mac で流す。
#
# 使い方:
#   scripts/ios.sh check               つなぎと登録の試験を流し、シミュレーター向けと端末向けに組み立てる(ios/build に)
#   scripts/ios.sh sim with <コマンド…> 試し用のシミュレーターを使って、コマンドを流す(窓は出さない。人のものは使わない)。
#                                      いつも「重い」の列で待ってから流し、1台を使い回す。中身は試しごとに戻し、10 分使わなければ止める
#   コマンドの中で:
#   scripts/ios.sh sim run <置き場> [pair]
#                                      アプリを入れ直して立ち上げる。pair を付けると、置き場(scripts/verify.sh new が出した
#                                      もの)の本体の口を入れて番号を出し、QR を読んだことにして登録まで進める
#   scripts/ios.sh sim shot <ファイル.png>
#   scripts/ios.sh sim off             いますぐ止める(コマンドの外で。動いている試しがあれば、終わるのを列で待つ)
#   scripts/ios.sh device [--to <端末の名前か機種>] [--open]
#                                      本物の iPhone 向けに署名して組み立て、上書きで入れる(アプリは消さないので、登録は残るはず)。
#                                      流すのは窓口だけで、毎回、人に声をかけてから。鍵束の許可の窓が出たら、人が押す
#   scripts/ios.sh device --build-only 署名して組み立てるところまで(端末には触らない)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
die() { echo "ios.sh: $*" >&2; exit 1; }
# Nix の開発の環境が指す SDK には、iOS のものが無い
unset SDKROOT
export DEVELOPER_DIR="${GARENNE_XCODE:-/Applications/Xcode.app/Contents/Developer}"
[ -d "$DEVELOPER_DIR/Platforms/iPhoneOS.platform" ] || die "iOS の SDK の入った Xcode が無い: $DEVELOPER_DIR(GARENNE_XCODE で変えられる)"
xc() { /usr/bin/xcrun "$@"; }

app="$root/ios/build/Build/Products/Debug-iphonesimulator/Garenne.app"
name=garenne-verify

build() {
  local conf="$1" dest="$2"
  shift 2
  xc xcodebuild -quiet -project "$root/ios/Garenne.xcodeproj" -scheme Garenne -configuration "$conf" \
    -destination "$dest" -derivedDataPath "$root/ios/build" GARENNE_TEAM_ID= GARENNE_BUNDLE_ID=dev.garenne.phone "$@" build
}

check() {
  /usr/bin/python3 -I "$root/scripts/ios-device-test.py"
  xc swift test --package-path "$root/ios/Kit"
  # 手元の Team ID とアプリの ID は使わない(記録に出さない)。シミュレーターでは、署名はその場限りのものになる
  build Debug 'generic/platform=iOS Simulator'
  # 端末向けは、シミュレーターと違うところ(カメラ、つなぐ先の絞り)があるので、署名せずに組み立てるところまで見る
  build Release 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO
  echo "通った: $app"
}

# 試し用のシミュレーターの ID と様子(無ければ何も出さない)。人のものは、名前が違うので出ない
ours() {
  xc simctl list devices -j | /usr/bin/python3 -I -c '
import json, sys
found = [d for ds in json.load(sys.stdin)["devices"].values() for d in ds if d["name"] == sys.argv[1] and d.get("isAvailable", True)]
print(*(f"{d[\"udid\"]} {d[\"state\"]}" for d in found[:1]))' "$name"
}

# 本体の口を入れて、登録の番号を出し、QR の中身を出す
link() {
  local rev
  rev="$(tail -1 "$root/schema/revisions.txt" | cut -d' ' -f1)"
  /usr/bin/python3 -I - "$1/screen.sock" "$rev" <<'PY'
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(20)
s.connect(sys.argv[1])
f = s.makefile("rw")
def ask(i, **req):
    f.write(json.dumps({"id": i, **req}) + "\n")
    f.flush()
    for line in f:
        got = json.loads(line)
        # 頼みの答えの間に、一覧の知らせが混ざる
        if got.get("id") == i:
            return got
    sys.exit("本体が切った")
ask(1, op="hello", revision=int(sys.argv[2]))
ask(2, op="phone_switch", on=True)
got = ask(3, op="phone_pair")
p = (got.get("phone") or {}).get("pairing") or sys.exit(f"番号が出ない: {got}")
print(p["url"])
PY
}

# 使っていないシミュレーターを止める番(1つだけ)と、使った記録
state="${XDG_STATE_HOME:-$HOME/.local/state}/garenne/ios-sim"
idle="${GARENNE_IOS_SIM_IDLE:-600}"
load() { /usr/sbin/sysctl -n vm.loadavg | tr -d '{}' | awk '{print $1}'; }

# 様子の変わり目(止まりかけ・立ち上がりかけ)が済むまで待って、ID と様子を出す
settled() {
  local got
  for _ in $(seq 60); do
    got="$(ours)"
    case "${got#* }" in "" | Shutdown | Booted) echo "$got"; return ;; esac
    sleep 1
  done
  die "シミュレーターの様子が変わり続けている: $got"
}

# 前の試しの中身を残さない。消して作り直すと、立ち上げ直しになって重いので、アプリとキーチェーンだけを戻す
wipe() {
  xc simctl terminate "$1" dev.garenne.phone >/dev/null 2>&1 || true
  xc simctl uninstall "$1" dev.garenne.phone >/dev/null 2>&1 || true
  xc simctl keychain "$1" reset
}

# 使い終わったあとの番。待つあいだに次の試しが始まれば、番号が替わるので、何もしない
rest() {
  local id="$1" turn="$2"
  # ワークフローの段の中では、残した子が止められるので、番を置かずにすぐ止める
  if env | grep -q '^GARENNE_STEP_'; then
    xc simctl shutdown "$id" || true
    return
  fi
  # shellcheck disable=SC2016
  nohup /bin/bash -c '
    sleep "$1"
    [ "$(cat "$2/turn" 2>/dev/null)" = "$3" ] && exec /usr/bin/xcrun simctl shutdown "$4"' \
    garenne-ios-sim-idle "$idle" "$state" "$turn" "$id" </dev/null >/dev/null 2>&1 &
}

# 「重い」の列の中で流し直す。頼み方に関わらず、シミュレーターを使うものは1つずつになる(軽い枠の中からでも、重い枠を待つ)
queued() {
  if [ -n "${GARENNE_IOS_SIM_TURN:-}" ]; then
    [ "${GARENNE_QUEUE_WEIGHT:-}" = heavy ] || die "「重い」の列に並べなかった(garenne が古いか、本体が動いていない)。列の外では、シミュレーターを使わない"
    return 0
  fi
  local g
  g="$(command -v garenne)" || die "garenne が無いので、列に並べない。列の外では、シミュレーターを使わない"
  GARENNE_IOS_SIM_TURN=1 exec "$g" queue run --priority trial -- "$root/scripts/ios.sh" "$@"
}

with() {
  local got id was=booted from before turn code=0
  mkdir -p "$state"
  turn="$$-$(date +%s)"
  echo "$turn" > "$state/turn"
  got="$(settled)"
  id="${got%% *}"
  from="$(date +%s)"
  before="$(load)"
  if [ -z "$id" ]; then
    was=created
    id="$(xc simctl create "$name" "iPhone 18 Pro")"
    got="$id Shutdown"
  fi
  # shellcheck disable=SC2064
  trap "rest $id $turn" EXIT
  if [ "${got#* }" = Shutdown ]; then
    [ "$was" = created ] || was=shutdown
    xc simctl bootstatus "$id" -b >/dev/null 2>&1
  fi
  wipe "$id"
  # 立てるのと使い回すのとで、どれだけ違うかを後で比べられるように残す
  printf '{"at":%s,"was":"%s","ready_s":%s,"load_before":%s,"load_after":%s}\n' \
    "$from" "$was" "$(($(date +%s) - from))" "$before" "$(load)" >> "$state/uses.jsonl"
  GARENNE_IOS_SIM="$id" "$@" || code=$?
  wipe "$id"
  return "$code"
}

sim() {
  local cmd="${1:-}" id="${GARENNE_IOS_SIM:-}" got
  case "$cmd" in
    with)
      [ $# -gt 1 ] || die "使い方: ios.sh sim with <コマンド…>"
      [ -z "$id" ] || die "もうシミュレーターを使っている"
      queued sim "$@"
      shift
      with "$@"
      return
      ;;
    off)
      [ -z "$id" ] || die "使っているあいだは止めない"
      queued sim off
      got="$(settled)"
      [ "${got#* }" != Booted ] || xc simctl shutdown "${got%% *}"
      return
      ;;
    run | shot) [ -n "$id" ] || die "シミュレーターは、scripts/ios.sh sim with <コマンド…> の中で使う" ;;
    *) die "使い方: ios.sh sim with <コマンド…> | run <置き場> [pair] | shot <ファイル> | off" ;;
  esac
  case "$cmd" in
    run)
      case "${2:-}" in /tmp/gv.*) ;; *) die "置き場(scripts/verify.sh new が出した /tmp/gv.…)を渡す" ;; esac
      [ -d "$app" ] || die "先に scripts/ios.sh check を流す"
      local qr=""
      [ "${3:-}" != pair ] || qr="$(link "$2")"
      xc simctl terminate "$id" dev.garenne.phone 2>/dev/null || true
      xc simctl install "$id" "$app"
      if [ -n "$qr" ]; then
        SIMCTL_CHILD_GARENNE_TRIAL_QR="$qr" SIMCTL_CHILD_GARENNE_TRIAL_GO="${GARENNE_TRIAL_GO-1}" \
          xc simctl launch "$id" dev.garenne.phone
      else
        SIMCTL_CHILD_GARENNE_TRIAL_SHOW="${GARENNE_TRIAL_SHOW-}" xc simctl launch "$id" dev.garenne.phone
      fi
      ;;
    shot) xc simctl io "$id" screenshot "${2:?撮る先のファイル}" ;;
  esac
}

case "${1:-}" in
  check) check ;;
  sim) shift; sim "$@" ;;
  device) shift; exec /usr/bin/python3 -I "$root/scripts/ios-device.py" "$@" ;;
  *) die "使い方: ios.sh check | sim … | device …" ;;
esac
