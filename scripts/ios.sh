#!/usr/bin/env bash
# iPhone のアプリを、組み立てて試す。Xcode と iOS の SDK が要るので、Nix の検査にも CI にも入らない。手元の Mac で流す。
#
# 使い方:
#   scripts/ios.sh check               つなぎと登録の試験を流し、シミュレーター向けと端末向けに組み立てる(ios/build に)
#   GARENNE_IOS_SIM_SAID=<人の言葉> scripts/ios.sh sim with <コマンド…>
#                                      試し用のシミュレーターを1台立てて、コマンドを流し、終わったら止める(窓は出さない)。ふだんは
#                                      使わない。人がよいと言ったときだけ。いつも「重い」の列で待ってから流す
#   コマンドの中で:
#   scripts/ios.sh sim run <置き場> [pair]
#                                      アプリを入れ直して立ち上げる。pair を付けると、置き場(scripts/verify.sh new が出した
#                                      もの)の本体の口を入れて番号を出し、QR を読んだことにして登録まで進める
#   scripts/ios.sh sim shot <ファイル.png>
#   scripts/ios.sh sim off             残っていれば止める(コマンドの外で。動いている試しがあれば、終わるのを列で待つ)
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

build() {
  local conf="$1" dest="$2"
  shift 2
  "$root/scripts/swiftterm.sh"
  xc xcodebuild -quiet -project "$root/ios/Garenne.xcodeproj" -scheme Garenne -configuration "$conf" \
    -destination "$dest" -derivedDataPath "$root/ios/build" GARENNE_TEAM_ID= GARENNE_BUNDLE_ID=dev.garenne.phone "$@" build
}

check() {
  /usr/bin/python3 -I "$root/scripts/ios-device-test.py"
  /usr/bin/python3 -I "$root/scripts/ios-sim-test.py"
  xc swift test --package-path "$root/ios/Kit"
  "$root/scripts/swiftterm.sh"
  xc swift test --package-path "$root/ios/Terminal"
  # 手元の Team ID とアプリの ID は使わない(記録に出さない)。シミュレーターでは、署名はその場限りのものになる
  build Debug 'generic/platform=iOS Simulator'
  # 端末向けは、シミュレーターと違うところ(カメラ、つなぐ先の絞り)があるので、署名せずに組み立てるところまで見る
  build Release 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO
  echo "通った: $app"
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

sim() {
  local cmd="${1:-}" id
  case "$cmd" in
    run | shot) id="$(/usr/bin/python3 -I "$root/scripts/ios-sim.py" id)" ;;
    *) exec /usr/bin/python3 -I "$root/scripts/ios-sim.py" "$@" ;;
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
  device) "$root/scripts/swiftterm.sh"; shift; exec /usr/bin/python3 -I "$root/scripts/ios-device.py" "$@" ;;
  *) die "使い方: ios.sh check | sim … | device …" ;;
esac
