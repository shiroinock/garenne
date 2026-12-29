"""`scripts/ios.sh sim` の中身:試し用のシミュレーターを1台だけ持ち、使い回す。

- 立ち上げるときに 100 を超えるプロセスが一度に動くので、いつも garenne の「重い」の列で待ってから使う。
- 使うあいだは、この Mac に1つだけの鍵(flock)を持つ。列が並べて流しても、別の本体の列から来ても、重ならない。
  鍵は、持ち主が強制終了しても外れる。
- 中のプロセスは、背景の仕事の優先度で動かす(人の作業を遅くしない)。画面を描くものと、試すアプリだけは、ふつうに戻す。
- 使うのは、自分で作って番号を控えた1台だけ。名前では選ばない(人のものを触らないように)。
- しばらく使わなければ、番(watch)が止める。番は使い始めに立てるので、試しが強制終了しても止まる。
"""

import ctypes
import datetime
import fcntl
import json
import os
import pwd
import shutil
import signal
import subprocess
import sys
import threading
import time

APP = "dev.garenne.phone"
# 試しの中のコマンドに渡す印(端末の番号と、何回目か)。env.sh は GARENNE_* を消すので、頭を変える
TURN = "IOS_SIM_TURN"
IDLE = 600


def xcrun():
    return os.environ.get("GARENNE_FAKE_XCRUN") or "/usr/bin/xcrun"


def state_dir():
    # 試しの置き場の env.sh は HOME も XDG も替えうるので、いつも同じ所にする
    home = pwd.getpwuid(os.getuid()).pw_dir
    return os.environ.get("GARENNE_FAKE_SIM_STATE") or f"{home}/.local/state/garenne/ios-sim"


def die(why):
    sys.exit(f"ios.sh sim: {why}")


def ctl(*args, check=True):
    r = subprocess.run([xcrun(), "simctl", *args], capture_output=True, text=True)
    if check and r.returncode != 0:
        die(f"simctl {args[0]} が失敗した: {(r.stderr or r.stdout).strip()[:300]}")
    return r


def path(name):
    return os.path.join(state_dir(), name)


def read(name):
    try:
        with open(path(name), encoding="utf-8") as f:
            return f.read().strip()
    except FileNotFoundError:
        return ""


def write(name, text):
    with open(path(name) + ".tmp", "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(path(name) + ".tmp", path(name))


def lock(name, wait):
    """鍵を取る。持ち主がいて、待たないなら None。返したものを閉じるか、プロセスが終われば外れる"""
    f = open(path(name), "a", encoding="utf-8")
    try:
        fcntl.flock(f, fcntl.LOCK_EX | (0 if wait else fcntl.LOCK_NB))
        return f
    except BlockingIOError:
        f.close()
        return None


def ours():
    """控えた1台の、番号と様子。控えが無いか、もう消えていれば無し"""
    udid = read("udid")
    if not udid:
        return "", ""
    devices = json.loads(ctl("list", "devices", "-j").stdout)["devices"]
    for d in (d for ds in devices.values() for d in ds):
        if d["udid"] == udid and d.get("isAvailable", True):
            return udid, d["state"]
    return "", ""


def settled():
    """様子の変わり目が済むまで待つ"""
    for _ in range(120):
        udid, state = ours()
        if state in ("", "Shutdown", "Booted"):
            return udid, state
        time.sleep(1)
    die(f"シミュレーターの様子が変わり続けている({state})")


def wipe(udid):
    """前の試しの中身を残さない。消して作り直すと立ち上げ直しになって重いので、アプリとキーチェーンだけを戻す"""
    ctl("terminate", udid, APP, check=False)
    ctl("uninstall", udid, APP, check=False)
    if ctl("get_app_container", udid, APP, check=False).returncode == 0:
        die("前の試しのアプリを消せない。scripts/ios.sh sim off で止めてから、やり直す")
    ctl("keychain", udid, "reset")


def load():
    return round(os.getloadavg()[0], 1)


# macOS の優先度の口(sys/resource.h)。背景の仕事にすると、空いている分だけで動く。子にも受け継がれる
PRIO_DARWIN_PROCESS, PRIO_DARWIN_BG = 4, 0x1000
# ふつうの優先度で動かすもの:画面を描くものと、試すアプリ
FRONT = ("SpringBoard", "backboardd", "Garenne")


def inside(udid):
    """シミュレーター `udid` の中のプロセス(番号と、プログラムの名前)"""
    out = subprocess.run(["/bin/ps", "-axo", "pid=,ppid=,command="], capture_output=True, text=True).stdout
    rows = [r.split(None, 2) for r in out.splitlines()]
    rows = [(int(r[0]), int(r[1]), r[2]) for r in rows if len(r) == 3]
    found = {pid: "launchd_sim" for pid, _, cmd in rows if "launchd_sim" in cmd.split()[0] and udid in cmd}
    while True:
        new = {pid: cmd.split()[0].rsplit("/", 1)[-1] for pid, up, cmd in rows if up in found and pid not in found}
        if not new:
            return found
        found |= new


def calm(udid, stop):
    """中のプロセスを、背景の仕事にし続ける(あとから立つものも、立て直されるものもある)"""
    libc = ctypes.CDLL(None, use_errno=True)
    done = {}
    while not stop.wait(0.3 if len(done) < 50 else 1):
        now = inside(udid)
        done = {pid: name for pid, name in done.items() if now.get(pid) == name}
        for pid, name in now.items():
            if pid not in done:
                libc.setpriority(PRIO_DARWIN_PROCESS, pid, 0 if name in FRONT else PRIO_DARWIN_BG)
                done[pid] = name


def watch(idle):
    """使われなくなって `idle` 秒たったら止める。1つだけ動く"""
    mine = lock("watch.lock", wait=False)
    if mine is None:
        return
    while True:
        time.sleep(min(15, idle))
        using = lock("lock", wait=False)
        if using is None:
            continue
        with using:
            if time.time() - os.path.getmtime(path("used")) < idle:
                continue
            udid, state = ours()
            if state not in ("", "Shutdown"):
                ctl("shutdown", udid, check=False)
                # 止まらなければ、また見に来る
                if ours()[1] not in ("", "Shutdown"):
                    continue
            # 次に使うものが、終わりかけの番を見て、番を立てずに済ませないように、使う鍵を持ったまま番をやめる
            mine.close()
            return


def spawn_watch():
    """番を立てる。頼んだ側の子孫のままだと、段やセッションの終わりに一緒に止められ、シミュレーターだけが残るので、間の
    プロセスをすぐに終わらせて切り離す"""
    keep = ("HOME", "PATH", "TMPDIR", "USER", "GARENNE_FAKE_XCRUN", "GARENNE_FAKE_SIM_STATE", "DEVELOPER_DIR", "FAKE_DIR")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    cmd = [sys.executable, "-I", os.path.abspath(__file__), "watch", os.environ.get("GARENNE_IOS_SIM_IDLE") or str(IDLE)]
    sys.stdout.flush()
    sys.stderr.flush()
    middle = os.fork()
    if middle:
        os.waitpid(middle, 0)
        return
    try:
        os.setsid()
        if os.fork() == 0:
            null = os.open(os.devnull, os.O_RDWR)
            for fd in (0, 1, 2):
                os.dup2(null, fd)
            os.execve(cmd[0], cmd, env)
    finally:
        os._exit(0)


def queued(what, argv):
    """garenne の「重い」の列の中で、自分を流し直す"""
    # 置き場の本体の列に並んでも、この Mac のほかの重いものを待たない。元の本体の場所は、ここからは分からない
    if "/gv." in os.environ.get("GARENNE_CORE_SOCK", ""):
        die("置き場の env.sh を読む前のシェルから流す(env.sh は、流す台本の中で読む)")
    garenne = shutil.which("garenne")
    if not garenne:
        die("garenne が無いので、列に並べない。列の外では、シミュレーターを使わない")
    os.execv(garenne, [garenne, "queue", "run", "--", sys.executable, "-I", os.path.abspath(__file__), "inner", what, *argv])


def inner(what, argv):
    if os.environ.get("GARENNE_QUEUE_WEIGHT") != "heavy":
        die("「重い」の列に並べなかった(garenne が古いか、本体が動いていない)。列の外では、シミュレーターを使わない")
    os.makedirs(state_dir(), mode=0o700, exist_ok=True)
    with lock("lock", wait=True):
        if what == "off":
            udid, state = settled()
            if state == "Booted":
                ctl("shutdown", udid)
            return 0
        return session(argv)


def session(argv):
    for s in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(s, lambda n, _: sys.exit(128 + n))
    began, before = time.time(), load()
    udid, state = settled()
    was = {"": "created", "Shutdown": "shutdown", "Booted": "booted"}[state]
    if not udid:
        udid = ctl("create", "garenne-verify", "iPhone 18 Pro").stdout.strip()
        write("udid", udid)
    # 立ち上げる前に番を立てる(立ち上げている途中で強制終了されても、止まるように)
    write("used", "")
    spawn_watch()
    stop = threading.Event()
    threading.Thread(target=calm, args=(udid, stop), daemon=True).start()
    if state != "Booted":
        ctl("bootstatus", udid, "-b")
    wipe(udid)
    turn = f"{udid} {os.getpid()}-{int(began)}"
    write("turn", turn)
    ready = time.time()
    try:
        return subprocess.run(argv, env={**os.environ, TURN: turn}).returncode
    finally:
        stop.set()
        write("turn", "")
        write("used", "")
        # 立てるのと使い回すのとで、どれだけ違うかを、後で比べられるように残す
        line = {"at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"), "was": was}
        line |= {"ready_s": round(ready - began, 1), "used_s": round(time.time() - ready, 1)}
        line |= {"load_before": before, "load_after": load()}
        with open(path("uses.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(line) + "\n")
        wipe(udid)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def mine():
    """試しの中から:使ってよい端末の番号。試しが終わったあとに残った子は断る"""
    turn = os.environ.get(TURN, "")
    if not turn:
        die("scripts/ios.sh sim with <コマンド…> の中で使う")
    # 印が同じでも、鍵の持ち主が強制終了していれば、もう終わっている
    # (番も、止めどきを見るあいだだけ鍵を持つので、持ち主が生きているかも見る)
    if turn != read("turn") or not alive(int(turn.split()[1].split("-")[0])) or lock("lock", wait=False) is not None:
        die("この試しは、もう終わっている")
    print(turn.split()[0])


def main():
    what, argv = (sys.argv[1] if len(sys.argv) > 1 else ""), sys.argv[2:]
    if what == "watch":
        return watch(float(argv[0]))
    if what == "inner":
        return inner(argv[0], argv[1:])
    if what == "id":
        return mine()
    if (what == "with" and argv) or (what == "off" and not argv):
        if os.environ.get(TURN):
            die("もうシミュレーターを使っている")
        return queued(what, argv)
    die("使い方: ios.sh sim with <コマンド…> | run <置き場> [pair] | shot <ファイル> | off")


if __name__ == "__main__":
    sys.exit(main())
