"""`scripts/ios-sim.py` を、xcrun と garenne の振りで確かめる(本物のシミュレーターも列も使わない)。`scripts/ios.sh check` から流す"""

import json
import os
import pathlib
import shlex
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import warnings

SIM = pathlib.Path(__file__).resolve().parent / "ios-sim.py"

XCRUN = r'''#!/usr/bin/python3 -I
import json, os, sys
d, a = os.environ["FAKE_DIR"], sys.argv[2:]
with open(d + "/calls", "a") as f:
    f.write(" ".join(a) + "\n")
def load():
    with open(d + "/devices") as f:
        return json.load(f)
def save(v):
    with open(d + "/devices.tmp", "w") as f:
        json.dump(v, f)
    os.replace(d + "/devices.tmp", d + "/devices")
def turn(udid, state):
    v = load()
    for x in v:
        if x["udid"] == udid:
            x["state"] = state
    save(v)
if a[0] == "list":
    print(json.dumps({"devices": {"r": load()}}))
elif a[0] == "create":
    v = load()
    udid = "OURS-%d" % len(v)
    save(v + [{"udid": udid, "name": a[1], "state": "Shutdown"}])
    print(udid)
elif a[0] == "bootstatus":
    turn(a[1], "Booted")
elif a[0] == "shutdown":
    turn(a[1], "Shutdown")
elif a[0] == "get_app_container":
    sys.exit(0 if os.path.exists(d + "/stuck") else 1)
'''

GARENNE = r'''#!/usr/bin/python3 -I
import os, sys
with open(os.environ["FAKE_DIR"] + "/queue", "a") as f:
    f.write("%s %s\n" % (" ".join(sys.argv[1:4]), os.environ.get("GARENNE_CORE_SOCK", "-")))
if "old" not in os.environ.get("FAKE_QUEUE", ""):
    os.environ["GARENNE_QUEUE_WEIGHT"] = "heavy"
os.environ["GARENNE_QUEUE_HELD"] = "sock"
os.execv(sys.argv[4], sys.argv[4:])
'''


class SimTest(unittest.TestCase):
    def setUp(self):
        # 番は、親より長く動く
        warnings.simplefilter("ignore", ResourceWarning)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)
        (self.dir / "bin").mkdir()
        for name, text in (("xcrun", XCRUN), ("garenne", GARENNE)):
            (self.dir / "bin" / name).write_text(text.replace("/usr/bin/python3", sys.executable))
            (self.dir / "bin" / name).chmod(0o755)
        # 人が、同じ名前のものを持っている
        self.people = {"udid": "PEOPLE", "name": "garenne-verify", "state": "Booted"}
        (self.dir / "devices").write_text(json.dumps([self.people]))
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("GARENNE_", "IOS_SIM"))}
        self.env |= {
            "PATH": f"{self.dir}/bin:{os.environ['PATH']}",
            "FAKE_DIR": str(self.dir),
            "GARENNE_FAKE_XCRUN": f"{self.dir}/bin/xcrun",
            "GARENNE_FAKE_SIM_STATE": f"{self.dir}/state",
            "GARENNE_IOS_SIM_IDLE": "1.5",
            # 振りの指定を落としても、本物の simctl が動かないように(本物の xcrun は、これが無いフォルダなら失敗する)
            "DEVELOPER_DIR": "/nonexistent",
        }

    def start(self, *args, **env):
        cmd = [sys.executable, "-I", str(SIM), *args]
        pipe = subprocess.PIPE
        return subprocess.Popen(cmd, env={**self.env, **env}, stdout=pipe, stderr=pipe, text=True)

    def go(self, *args, **env):
        p = self.start(*args, **env)
        out, err = p.communicate(timeout=60)
        return p.returncode, out, err

    def text(self, name):
        p = self.dir / name
        return p.read_text() if p.exists() else ""

    def ours(self):
        return [d for d in json.loads(self.text("devices")) if d["udid"] != "PEOPLE"]

    def until(self, what, ok):
        for _ in range(300):
            if ok():
                return
            time.sleep(0.05)
        self.fail(what)

    def test_one_simulator_is_reused_and_stops_when_idle(self):
        # 混んだ Mac でも、2回目を頼むまでに止まらない長さにする
        self.env["GARENNE_IOS_SIM_IDLE"] = "8"
        self.assertEqual(self.go("with", "sh", "-c", f"{shlex.quote(sys.executable)} -I {shlex.quote(str(SIM))} id; exit 7")[:2], (7, "OURS-1\n"))
        self.assertEqual(self.go("with", "true")[0], 0)
        self.assertEqual(len(self.ours()), 1)
        self.assertEqual(self.text("calls").count("bootstatus"), 1)
        uses = [json.loads(x)["was"] for x in self.text("state/uses.jsonl").splitlines()]
        self.assertEqual(uses, ["created", "booted"])
        self.until("止まらない", lambda: self.ours()[0]["state"] == "Shutdown")
        # 人のものには、名前が同じでも触らない
        self.assertIn(self.people, json.loads(self.text("devices")))
        self.assertNotIn("PEOPLE", self.text("calls"))

    def test_uses_do_not_overlap(self):
        log = self.dir / "log"
        # 列が並べて流しても、1つずつになる
        one = f"echo in >> {log}; sleep 0.5; echo out >> {log}"
        for p in [self.start("with", "sh", "-c", one) for _ in range(3)]:
            self.assertEqual(p.wait(60), 0)
            p.communicate()
        self.assertEqual(log.read_text().split(), ["in", "out"] * 3)

    def test_a_killed_use_does_not_leave_it_running(self):
        # 残った子は、鍵が外れたあとは使えない
        later = f"sleep 1; {shlex.quote(sys.executable)} -I {shlex.quote(str(SIM))} id > {self.dir}/later 2>&1"
        p = self.start("with", "sh", "-c", later)
        self.until("始まらない", lambda: self.text("state/turn"))
        # 列に並んだ側(鍵の持ち主)を、いきなり止める
        inner = int(self.text("state/turn").split()[1].split("-")[0])
        os.kill(inner, signal.SIGKILL)
        self.assertNotEqual(p.wait(30), 0)
        p.communicate()
        self.until("残った子が終わらない", lambda: self.text("later"))
        self.assertIn("もう終わっている", self.text("later"))
        self.until("止まらない", lambda: self.ours()[0]["state"] == "Shutdown")

    def test_only_inside_a_live_use(self):
        self.assertIn("の中で使う", self.go("id")[2])
        self.assertIn("もう終わっている", self.go("id", IOS_SIM_TURN="OURS-1 1-1")[2])
        self.assertIn("もうシミュレーターを使っている", self.go("with", "true", IOS_SIM_TURN="x")[2])

    def test_always_queues_on_this_mac(self):
        self.assertEqual(self.go("with", "true")[0], 0)
        self.assertEqual(self.text("queue"), "queue run -- -\n")
        # 試しの置き場の列には、並ばせない
        code, _, err = self.go("with", "true", GARENNE_CORE_SOCK="/tmp/gv.x/core.sock")
        self.assertNotEqual(code, 0)
        self.assertIn("env.sh を読む前", err)
        self.assertEqual(self.text("queue"), "queue run -- -\n")
        # 並べなければ、触らない
        calls = self.text("calls")
        code, _, err = self.go("with", "true", FAKE_QUEUE="old")
        self.assertNotEqual(code, 0)
        self.assertIn("列に並べなかった", err)
        self.assertEqual(self.text("calls"), calls)

    def test_the_watch_is_not_a_child(self):
        # 段やセッションの終わりは、頼んだ側の子孫をまとめて止める
        self.assertEqual(self.go("with", "true", GARENNE_IOS_SIM_IDLE="4")[0], 0)
        ps = subprocess.run(["ps", "-axo", "ppid=,command="], capture_output=True, text=True).stdout
        watch = [x.split()[0] for x in ps.splitlines() if x.endswith(f"{SIM} watch 4")]
        self.assertEqual(watch, ["1"])
        self.until("止まらない", lambda: self.ours()[0]["state"] == "Shutdown")

    def test_does_not_go_on_with_the_old_app(self):
        (self.dir / "stuck").touch()
        code, out, err = self.go("with", "echo", "ran")
        self.assertNotEqual(code, 0)
        self.assertEqual(out, "")
        self.assertIn("消せない", err)


if __name__ == "__main__":
    unittest.main()
