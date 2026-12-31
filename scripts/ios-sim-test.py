"""`scripts/ios-sim.py` を、xcrun と garenne の振りで確かめる(本物のシミュレーターも列も使わない)。`scripts/ios.sh check` から流す"""

import json
import os
import pathlib
import select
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
    if os.path.exists(d + "/slow"):
        import time
        with open(d + "/slow") as f:
            time.sleep(float(f.read() or 60))
    turn(a[1], "Booted")
    open(d + "/booted", "a").write("x")
elif a[0] == "shutdown":
    if os.path.exists(d + "/nostop"):
        sys.exit(1)
    turn(a[1], "Shutdown")
elif a[0] == "keychain" and os.path.exists(d + "/stall"):
    import time
    open(d + "/reports/Early-2026-01-02-000000.ips", "w").write(a[1])
    time.sleep(40)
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
        self.alive, self.held = os.pipe()
        self.addCleanup(self.wait_for_all)
        (self.dir / "bin").mkdir()
        for name, text in (("xcrun", XCRUN), ("garenne", GARENNE)):
            (self.dir / "bin" / name).write_text(text.replace("/usr/bin/python3", sys.executable))
            (self.dir / "bin" / name).chmod(0o755)
        # 要らないものは、もう切ってあることにする(数が多いので、切るところは別に見る)
        (self.dir / "state").mkdir()
        (self.dir / "state/quiet").write_text("OURS-1")
        # 人が、同じ名前のものを持っている
        self.people = {"udid": "PEOPLE", "name": "garenne-verify", "state": "Booted"}
        (self.dir / "devices").write_text(json.dumps([self.people]))
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("GARENNE_", "IOS_SIM"))}
        self.env |= {
            "PATH": f"{self.dir}/bin:{os.environ['PATH']}",
            "FAKE_DIR": str(self.dir),
            "GARENNE_FAKE_XCRUN": f"{self.dir}/bin/xcrun",
            "GARENNE_FAKE_SIM_STATE": f"{self.dir}/state",
            "GARENNE_IOS_SIM_SAID": "流していいよ",
            "GARENNE_FAKE_REPORTS": f"{self.dir}/reports",
            # 振りの指定を落としても、本物の simctl が動かないように(本物の xcrun は、これが無いフォルダなら失敗する)
            "DEVELOPER_DIR": "/nonexistent",
        }

    def wait_for_all(self):
        """立てたものが全部終わるまで待つ。番は切り離されて動き続け、消している途中のフォルダにも鍵のファイルを作る"""
        # 使っているものはもういないと書けば、番は次に見たときにやめる
        (self.dir / "state/busy").write_text("")
        os.close(self.held)
        # 書く側を持っているものが全部終わると、読む側が終わりになる
        ended = select.select([self.alive], [], [], 60)[0]
        os.close(self.alive)
        self.assertTrue(ended, "番が終わらない")

    def start(self, *args, **env):
        cmd = [sys.executable, "-I", str(SIM), *args]
        pipe = subprocess.PIPE
        return subprocess.Popen(cmd, env={**self.env, **env}, stdout=pipe, stderr=pipe, text=True, pass_fds=[self.held])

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

    def test_one_simulator_is_kept_and_stopped_after_each_use(self):
        inside = f"{shlex.quote(sys.executable)} -I {shlex.quote(str(SIM))} id; exit 7"
        self.assertEqual(self.go("with", "sh", "-c", inside)[:2], (7, "OURS-1\n"))
        self.assertEqual([d["state"] for d in self.ours()], ["Shutdown"])
        self.assertEqual(self.go("with", "true")[0], 0)
        self.assertEqual([d["state"] for d in self.ours()], ["Shutdown"])
        self.assertEqual([json.loads(x)["said"] for x in self.text("state/uses.jsonl").splitlines()], ["流していいよ"] * 2)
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
        later = f"echo > {self.dir}/child; sleep 1; {shlex.quote(sys.executable)} -I {shlex.quote(str(SIM))} id > {self.dir}/later 2>&1"
        p = self.start("with", "sh", "-c", later)
        # 番号を書いてから子を立てるので、番号だけを見て止めると、子がまだいないことがある
        self.until("始まらない", lambda: self.text("child"))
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
        code, _, err = self.go("with", "true", GARENNE_TRIALS="/x/trials")
        self.assertNotEqual(code, 0)
        self.assertIn("env.sh を読む前", err)
        self.assertEqual(self.text("queue"), "queue run -- -\n")
        # 並べなければ、触らない
        # 番は、少しあとまで一覧を見ることがある
        touched = lambda: [x for x in self.text("calls").splitlines() if not x.startswith("list")]  # noqa: E731
        calls = touched()
        code, _, err = self.go("with", "true", FAKE_QUEUE="old")
        self.assertNotEqual(code, 0)
        self.assertIn("列に並べなかった", err)
        self.assertEqual(touched(), calls)

    def test_the_watch_is_not_a_child(self):
        # 段やセッションの終わりは、頼んだ側の子孫をまとめて止める
        see = f"ps -axo ppid=,command= | grep '{SIM.name} watc[h]' | grep '{SIM.parent}'"
        out = self.go("with", "sh", "-c", see)[1]
        self.assertEqual([x.split()[0] for x in out.splitlines()], ["1"])

    def test_needs_the_words_of_a_person(self):
        for said in ("", "1", " ", "true"):
            code, _, err = self.go("with", "true", GARENNE_IOS_SIM_SAID=said)
            self.assertNotEqual(code, 0)
            self.assertIn("人の iPhone で確かめる", err)
        self.assertEqual(self.text("queue") + self.text("calls"), "")
        self.assertEqual(self.go("with", "true", GARENNE_IOS_SIM_SAID="OK")[0], 0)

    def test_a_crash_while_getting_ready_counts(self):
        (self.dir / "reports").mkdir()
        (self.dir / "stall").touch()
        began = time.time()
        code, out, err = self.go("with", "echo", "ran")
        self.assertNotEqual(code, 0)
        self.assertLess(time.time() - began, 20)
        self.assertEqual(out, "")
        self.assertIn("Early", err)

    def test_a_crash_at_the_very_end_counts(self):
        (self.dir / "reports").mkdir()
        code, _, err = self.go("with", "sh", "-c", f"echo OURS-1 > {self.dir}/reports/Late-2026-01-02-000000.ips")
        self.assertNotEqual(code, 0)
        self.assertIn("Late", err)

    def test_a_boot_asked_before_the_kill_is_undone(self):
        (self.dir / "slow").write_text("3")
        p = self.start("with", "true")
        self.until("立ち上げを頼まない", lambda: "bootstatus" in self.text("calls"))
        os.kill(int(self.text("state/busy")), signal.SIGKILL)
        p.wait(30)
        p.communicate()
        # 後始末が終わるまでは、次を始めない
        self.assertIn("後始末", self.go("with", "true")[2])
        # 残った立ち上げが、あとから効く
        self.until("立ち上がらない", lambda: self.text("booted"))
        self.until("止まらない", lambda: self.ours()[0]["state"] == "Shutdown")

    def test_a_simulator_that_does_not_stop_is_told(self):
        (self.dir / "nostop").touch()
        code, _, err = self.go("with", "true")
        self.assertNotEqual(code, 0)
        self.assertIn("止められない", err)
        (self.dir / "nostop").rename(self.dir / "stopnow")
        self.until("番が止めない", lambda: self.ours()[0]["state"] == "Shutdown")

    def test_a_crash_inside_ends_the_trial(self):
        reports = self.dir / "reports"
        reports.mkdir()
        # 前からあるものと、ほかの端末のもの、人のものは数えない
        (reports / "Old-2026-01-01-000000.ips").write_text("OURS-1")
        os.utime(reports / "Old-2026-01-01-000000.ips", (1, 1))
        late = f"echo PEOPLE > {reports}/Theirs-2026-01-02-000000.ips; sleep 1; echo OURS-1 > {reports}/MobileCal-2026-01-02-000000.ips; sleep 30; echo end"
        began = time.time()
        code, out, err = self.go("with", "sh", "-c", late)
        self.assertNotEqual(code, 0)
        self.assertLess(time.time() - began, 25)
        self.assertNotIn("end", out)
        self.assertIn("MobileCal", err)
        self.assertNotIn("Theirs", err)
        self.assertEqual(self.ours()[0]["state"], "Shutdown")

    def test_a_boot_that_never_ends_is_stopped(self):
        (self.dir / "slow").touch()
        code, out, err = self.go("with", "echo", "ran", GARENNE_FAKE_BOOT_LIMIT="1")
        self.assertNotEqual(code, 0)
        self.assertEqual(out, "")
        self.assertIn("立ち上がらない", err)

    def test_needless_services_are_turned_off_once(self):
        (self.dir / "state/quiet").write_text("")
        for _ in range(2):
            self.assertEqual(self.go("with", "true")[0], 0)
        self.assertEqual(self.text("calls").count("launchctl disable system/com.apple.intelligencetasksd"), 1)

    def test_does_not_go_on_with_the_old_app(self):
        (self.dir / "stuck").touch()
        code, out, err = self.go("with", "echo", "ran")
        self.assertNotEqual(code, 0)
        self.assertEqual(out, "")
        self.assertIn("消せない", err)


if __name__ == "__main__":
    unittest.main()
