#!/usr/bin/env bash
# iPhone のアプリを、組み立てて試す。Xcode と iOS の SDK が要るので、Nix の検査にも CI にも入らない。手元の Mac で流す。
#
# 使い方:
#   scripts/ios.sh check               つなぎと登録の試験を流し、シミュレーター向けと端末向けに組み立てる(ios/build に)
#   scripts/ios.sh sim new             試し用のシミュレーターを作って立ち上げ、その ID を出す(窓は出さない。人のものは使わない)
#   scripts/ios.sh sim run <ID> <置き場> [pair]
#                                      アプリを入れ直して立ち上げる。pair を付けると、置き場(scripts/verify.sh new が出した
#                                      もの)の本体の口を入れて番号を出し、QR を読んだことにして登録まで進める
#   scripts/ios.sh sim shot <ID> <ファイル.png>
#   scripts/ios.sh sim end <ID>        止めて消す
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

# ID が、sim new で作ったものか(人のシミュレーターに触らないように)
ours() {
  xc simctl list devices -j | /usr/bin/python3 -I -c '
import json, sys
all = [d for ds in json.load(sys.stdin)["devices"].values() for d in ds]
sys.exit(0 if any(d["udid"] == sys.argv[1] and d["name"] == sys.argv[2] for d in all) else 1)' "${1:-}" "$name" ||
    die "sim new で作ったものでない: ${1:-無し}"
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
  local cmd="${1:-}" id="${2:-}"
  case "$cmd" in
    new)
      id="$(xc simctl create "$name" "iPhone 18 Pro")"
      xc simctl bootstatus "$id" -b >/dev/null 2>&1
      echo "$id"
      ;;
    run)
      ours "$id"
      case "${3:-}" in /tmp/gv.*) ;; *) die "置き場(scripts/verify.sh new が出した /tmp/gv.…)を渡す" ;; esac
      [ -d "$app" ] || die "先に scripts/ios.sh check を流す"
      local qr=""
      [ "${4:-}" != pair ] || qr="$(link "$3")"
      xc simctl terminate "$id" dev.garenne.phone 2>/dev/null || true
      xc simctl install "$id" "$app"
      if [ -n "$qr" ]; then
        SIMCTL_CHILD_GARENNE_TRIAL_QR="$qr" SIMCTL_CHILD_GARENNE_TRIAL_GO="${GARENNE_TRIAL_GO-1}" \
          xc simctl launch "$id" dev.garenne.phone
      else
        SIMCTL_CHILD_GARENNE_TRIAL_SHOW="${GARENNE_TRIAL_SHOW-}" xc simctl launch "$id" dev.garenne.phone
      fi
      ;;
    shot) ours "$id"; xc simctl io "$id" screenshot "${3:?撮る先のファイル}" ;;
    end) ours "$id"; xc simctl shutdown "$id" || true; xc simctl delete "$id" ;;
    *) die "使い方: ios.sh sim new | run <ID> <置き場> [pair] | shot <ID> <ファイル> | end <ID>" ;;
  esac
}

case "${1:-}" in
  check) check ;;
  sim) shift; sim "$@" ;;
  device) shift; exec /usr/bin/python3 -I "$root/scripts/ios-device.py" "$@" ;;
  *) die "使い方: ios.sh check | sim … | device …" ;;
esac
