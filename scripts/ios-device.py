"""`scripts/ios.sh device` の中身:本物の iPhone 向けに署名して組み立て、入れる。

Team ID・アプリの ID・端末の番号と名前は、出さない・残さない。xcodebuild と devicectl の出力は、一時のフォルダに受けて、
失敗したときだけ、要る行を伏せて出す。
"""

import argparse
import json
import os
import plistlib
import re
import signal
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
XCRUN = os.environ.get("GARENNE_FAKE_XCRUN") or "/usr/bin/xcrun"


def die(why):
    sys.exit(f"ios.sh device: {why}")


def settings():
    """Local.xcconfig の値(有るかを見るのと、伏せるのにだけ使う)"""
    try:
        with open(f"{ROOT}/ios/Local.xcconfig", encoding="utf-8") as f:
            text = f.read()
    except FileNotFoundError:
        die("ios/Local.xcconfig が無い。人が ios/Local.example.xcconfig を写して、Team ID とアプリの ID を書く")
    got = dict(re.findall(r"^[ \t]*(GARENNE_\w+)[ \t]*=[ \t]*([^\s/]+)", text, re.M))
    for k, name in [("GARENNE_TEAM_ID", "Team ID"), ("GARENNE_BUNDLE_ID", "アプリの ID")]:
        if k not in got:
            die(f"ios/Local.xcconfig に {name}({k})が無い。人が書く")
    return got


def mask(text, secrets):
    for s in sorted({s for s in secrets if s}, key=len, reverse=True):
        text = text.replace(s, "〈伏せた〉")
    for p in [
        r"[0-9A-Fa-f]{8}-(?:[0-9A-Fa-f]{4}-){3}[0-9A-Fa-f]{12}",
        r"[0-9A-Fa-f]{8}-[0-9A-Fa-f]{16}",
        r"\b[0-9A-Fa-f]{24,}\b",
        r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+",
        # Team ID の形
        r"\b(?=[A-Z0-9]*[0-9])(?=[A-Z0-9]*[A-Z])[A-Z0-9]{10}\b",
        # xcodebuild の、行き先の並び({ platform:…, name:… })
        r"(?<=name:)[^,}\n]+",
        # 署名の名義
        r"(?<=Apple Development: )[^\"\n]+",
    ]:
        text = re.sub(p, "〈伏せた〉", text)
    return text.replace(os.path.expanduser("~"), "~")


def why(log, secrets):
    """失敗のわけの行だけを、伏せて返す"""
    lines = [x.strip() for x in log.splitlines() if re.search(r"error|errSec|失敗", x, re.I)]
    return mask("\n".join(dict.fromkeys(lines[:12])) or "(わけの行が無い)", secrets)


class Ctl:
    """devicectl。結果の JSON は、頼みごとに別のファイルに受ける"""

    def __init__(self, tmp):
        self.tmp, self.n = tmp, 0

    def __call__(self, *args):
        """結果を返す(失敗なら None と、その出力)"""
        self.n += 1
        out = f"{self.tmp}/ctl-{self.n}.json"
        r = subprocess.run([XCRUN, "devicectl", *args, "--json-output", out], capture_output=True, text=True)
        if r.returncode != 0:
            return None, r.stdout + r.stderr
        try:
            with open(out, encoding="utf-8") as f:
                return json.load(f).get("result") or {}, ""
        except (OSError, ValueError):
            return None, "error: devicectl の答えを読めない"


def field(d, group, *names):
    """devicectl の項目。名前と置き場が版で変わるので、どちらも見る"""
    old = {"hardware": "hardwareProperties", "connection": "connectionProperties", "state": "deviceProperties"}[group]
    for place in (d.get(old, {}), d.get("properties", {}).get(group, {})):
        for n in names:
            if isinstance(place.get(n), str):
                return place[n]
    return ""


def phones(got):
    """本物の iPhone だけ(シミュレーターも、同じ一覧に混ざる)"""
    out = []
    for d in got.get("devices", []):
        real = field(d, "hardware", "reality", "fidelity") == "physical"
        if real and field(d, "hardware", "deviceType", "productFamily") == "iPhone":
            out.append(d)
    return out


def pick(found, name):
    """入れる相手。1台なら、それ。2台以上なら、名前か機種で1つに決まるときだけ"""
    if name is not None:
        # 見えていないものも含めて、1台に決まるかを見る(同じ機種の、違うほうに入れないように)
        found = [d for d in found if name in (field(d, "state", "name"), field(d, "hardware", "marketingName"))]
        if len(found) != 1:
            die(f"--to に当たる iPhone が {len(found)} 台。端末の名前か機種を、1台に決まるように、そのまま書く")
    # 組にしてあるだけで、いまは見えていないものを外す
    near = [d for d in found if field(d, "connection", "tunnelState", "state") not in ("unavailable", "")]
    if not near:
        die("iPhone が見えない。人が、iPhone をケーブルでつなぎ、ロックを解いて「信頼」を押す")
    if len(near) > 1:
        kinds = "・".join(field(d, "hardware", "marketingName") or "機種が分からない" for d in near)
        die(f"iPhone が {len(near)} 台見える({kinds})。人に聞いて、--to <端末の名前か機種> で選ぶ")
    return near[0]


def check_lock(ctl, udid, secrets):
    got, log = ctl("device", "info", "lockState", "--device", udid)
    if got is None:
        die(f"iPhone と話せない。人が、ロックを解いて、つなぎ直す:\n{why(log, secrets)}")
    if got.get("passcodeRequired"):
        die("iPhone がロック中。人が、ロックを解く")


class Args(argparse.ArgumentParser):
    def error(self, message):
        # 打ったものに端末の名前が入りうるので、写さない
        die("指定が読めない。使い方は --help(空白の入った端末の名前は、引用符で囲む)")


def git(*args):
    return subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True, check=True).stdout.strip()


def main():
    a = Args(prog="ios.sh device")
    a.add_argument("--to", help="2台以上見えるときの、端末の名前か機種")
    a.add_argument("--open", action="store_true", help="入れたあとに立ち上げる")
    a.add_argument("--build-only", action="store_true", help="署名して組み立てるところまで(端末には触らない)")
    a = a.parse_args()
    secrets = list(settings().values())
    version = git("rev-parse", "--short=9", "HEAD") + ("(未コミットの変更あり)" if git("status", "--porcelain") else "")
    # 止められても、一時のフォルダ(端末の一覧と、署名したアプリ)を片付けてから終わる
    for s in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(s, lambda *_: die("止められた"))
    with tempfile.TemporaryDirectory(prefix="garenne-ios-") as tmp:
        ctl, udid = Ctl(tmp), ""
        # 組み立ての出力には、組にしてあるどの端末の名前も出うる。伏せるために、組み立てるだけのときも一覧は読む
        got, _ = ctl("list", "devices")
        if got is None:
            die("端末の一覧を読めない(わけには端末の名前が入りうるので、出さない)。人が Xcode を1度開いて、やり直す")
        for d in got.get("devices", []):
            secrets += [field(d, "hardware", "udid"), d.get("identifier"), field(d, "state", "name")]
        if not a.build_only:
            phone = pick(phones(got), a.to)
            udid = field(phone, "hardware", "udid")
            if not udid:
                die("iPhone の番号を読めない。Xcode の版が替わったのかもしれない")
            if field(phone, "state", "developerModeStatus") not in ("", "enabled"):
                die("iPhone のデベロッパモードが切れている。人が「設定」→「プライバシーとセキュリティ」→「デベロッパモード」を入れる")
            check_lock(ctl, udid, secrets)

        # 組み立てたものも記録も、手元に残さない。初めての署名と端末の登録は、Xcode の画面で人がする
        # (-allowProvisioningUpdates を付けると、Apple の開発者サイトの登録を変えうる)
        built = f"{tmp}/build"
        cmd = [XCRUN, "xcodebuild", "-quiet", "-project", f"{ROOT}/ios/Garenne.xcodeproj", "-scheme", "Garenne"]
        cmd += ["-configuration", "Release", "-destination", "generic/platform=iOS", "-derivedDataPath", built, "build"]
        print("組み立てている(1〜2分)…", flush=True)
        r = subprocess.run(cmd, capture_output=True, text=True)
        if r.returncode != 0:
            reason = why(r.stdout + r.stderr, secrets)
            die(f"組み立てられない。署名のことなら、人が Xcode で1度 ▶ を押してからやり直す:\n{reason}")
        app = f"{built}/Build/Products/Release-iphoneos/Garenne.app"
        if not a.build_only:
            # 組み立てているあいだに、ロックされたかもしれない
            check_lock(ctl, udid, secrets)
            got, log = ctl("device", "install", "app", "--device", udid, app)
            if got is None:
                die(f"入れられない:\n{why(log, secrets)}")
            if a.open:
                with open(f"{app}/Info.plist", "rb") as f:
                    bundle = plistlib.load(f)["CFBundleIdentifier"]
                got, log = ctl("device", "process", "launch", "--device", udid, bundle)
                if got is None:
                    die(f"入れたが、立ち上げられない({version}):\n{why(log, secrets)}")
    print(f"{'組み立てられた' if a.build_only else '入れた'}: {version}")


if __name__ == "__main__":
    main()
