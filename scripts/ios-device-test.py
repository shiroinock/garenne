"""`scripts/ios-device.py` を、xcrun の振りで確かめる(本物の端末にも Xcode にも触らない)。`scripts/ios.sh check` から流す"""

import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
UDID = "00008150-0011223344556677"
SECRETS = ["AB12CD34EF", "com.secret", "太郎", UDID]

FAKE = r'''#!/usr/bin/python3 -I
import json, os, plistlib, sys
case, a = os.environ["FAKE_CASE"].split(","), sys.argv[1:]
with open(os.environ["FAKE_CALLS"], "a") as f:
    f.write(" ".join(a) + "\n")
def out(v):
    with open(a[a.index("--json-output") + 1], "w") as f:
        json.dump({"result": v}, f)
def dev(kind, real, name, udid, state="connected", mode="enabled"):
    return {"identifier": "11111111-2222-3333-4444-555555555555", "connectionProperties": {"tunnelState": state},
            "deviceProperties": {"name": name, "developerModeStatus": mode},
            "hardwareProperties": {"deviceType": "iPhone", "marketingName": kind, "reality": real, "udid": udid}}
if a[0] == "xcodebuild":
    if "nobuild" in case:
        sys.exit("error: No profile for team 'AB12CD34EF' com.secret.app on 太郎の iPhone (UDID)\nnote: 関係ない行".replace("UDID", os.environ["FAKE_UDID"]))
    app = a[a.index("-derivedDataPath") + 1] + "/Build/Products/Release-iphoneos/Garenne.app"
    os.makedirs(app)
    with open(app + "/Info.plist", "wb") as f:
        plistlib.dump({"CFBundleIdentifier": "com.secret.app"}, f)
elif a[1:3] == ["list", "devices"]:
    found = [dev("iPhone 17", "simulated", "見本", "SIM"), dev("iPhone 15", "physical", "遠く", "FAR", state="unavailable")]
    if "none" not in case:
        mode = "disabled" if "nomode" in case else "enabled"
        found.append(dev("iPhone 18 Pro", "physical", "太郎の iPhone", os.environ["FAKE_UDID"], mode=mode))
    if "two" in case:
        found.append(dev("iPhone 16", "physical", "二台目", "SECOND"))
    out({"devices": found})
elif "lockState" in a:
    out({"passcodeRequired": "locked" in case})
elif "install" in a and "noinstall" in case:
    sys.exit("ERROR: 太郎の iPhone に入らない")
else:
    out({})
'''


class DeviceTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)
        self.repo = self.dir / "repo"
        (self.repo / "scripts").mkdir(parents=True)
        (self.repo / "ios").mkdir()
        shutil.copy(HERE / "ios-device.py", self.repo / "scripts")
        env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
        me = ["-c", "user.name=t", "-c", "user.email=t@example.com"]
        for args in (["init", "-q"], ["add", "."], [*me, "commit", "-q", "-m", "a"]):
            subprocess.run(["git", "-C", self.repo, *args], check=True, env=env)
        self.xcrun = self.dir / "xcrun"
        self.xcrun.write_text(FAKE)
        self.xcrun.chmod(0o755)
        self.config("GARENNE_TEAM_ID = AB12CD34EF\nGARENNE_BUNDLE_ID = com.secret.app\n")
        self.turn = 0

    def config(self, text):
        (self.repo / "ios/Local.xcconfig").write_text(text)

    def run_it(self, case="", *args):
        self.turn += 1
        calls = self.dir / f"calls-{self.turn}"
        calls.touch()
        env = {**os.environ, "GARENNE_FAKE_XCRUN": str(self.xcrun), "FAKE_CASE": case, "FAKE_CALLS": str(calls), "FAKE_UDID": UDID}
        cmd = [sys.executable, "-I", str(self.repo / "scripts/ios-device.py"), *args]
        r = subprocess.run(cmd, capture_output=True, text=True, env=env)
        text = r.stdout + r.stderr
        for s in SECRETS:
            self.assertNotIn(s, text, "伏せていない")
        return r.returncode, text, calls.read_text()

    def test_refuses_before_touching_the_phone(self):
        cases = [
            ("none", "見えない"),
            ("two", "2 台見える(iPhone 18 Pro・iPhone 16)"),
            ("nomode", "デベロッパモード"),
            ("locked", "ロック中"),
            ("nobuild", "組み立てられない"),
        ]
        for case, want in cases:
            with self.subTest(case):
                code, text, calls = self.run_it(case)
                self.assertNotEqual(code, 0)
                self.assertIn(want, text)
                self.assertNotIn("install", calls)
        self.assertNotIn("関係ない行", self.run_it("nobuild")[1])
        self.assertIn("入れられない", self.run_it("noinstall")[1])

    def test_needs_the_settings(self):
        self.config("GARENNE_TEAM_ID =\nGARENNE_BUNDLE_ID = com.secret.app\n")
        self.assertIn("Team ID", self.run_it()[1])
        shutil.move(self.repo / "ios/Local.xcconfig", self.dir / "moved")
        self.assertIn("Local.xcconfig が無い", self.run_it()[1])

    def test_installs_over_the_old_one(self):
        code, text, calls = self.run_it()
        self.assertEqual(code, 0, text)
        self.assertRegex(text, r"入れた: [0-9a-f]{9}")
        self.assertIn("未コミットの変更あり", text)
        self.assertIn(f"device install app --device {UDID} ", calls)
        self.assertNotIn("uninstall", calls)
        self.assertNotIn("launch", calls)
        self.assertNotIn("allowProvisioningUpdates", calls)
        self.assertIn("process launch", self.run_it("", "--open")[2])

    def test_picks_only_what_was_named(self):
        self.assertIn("install app --device SECOND ", self.run_it("two", "--to", "iPhone 16")[2])
        self.assertIn(f"install app --device {UDID} ", self.run_it("two", "--to", "太郎の iPhone")[2])
        self.assertIn("0 台", self.run_it("two", "--to", "見本")[1])
        # 空の名前を、指定なしとみなさない。打ち間違えても、名前を写さない
        for args in (["--to", ""], ["--to", "iPhone", "太郎"]):
            code, _, calls = self.run_it("", *args)
            self.assertNotEqual(code, 0)
            self.assertNotIn("install", calls)

    def test_build_only_leaves_the_phone_alone(self):
        code, text, calls = self.run_it("none", "--build-only")
        self.assertEqual(code, 0, text)
        self.assertNotIn("devicectl", calls)


if __name__ == "__main__":
    unittest.main()
