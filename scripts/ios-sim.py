"""`scripts/ios.sh sim` の中身:試し用のシミュレーターを1台だけ持ち、使い回す。

- 立ち上げるときに 100 を超えるプロセスが一度に動くので、いつも garenne の「重い」の列で待ってから使う。
- 使うあいだは、この Mac に1つだけの鍵(flock)を持つ。列が並べて流しても、別の本体の列から来ても、重ならない。
  鍵は、持ち主が強制終了しても外れる。
- 使うのは、自分で作って番号を控えた1台だけ。名前では選ばない(人のものを触らないように)。
- しばらく使わなければ、番(watch)が止める。番は使い始めに立てるので、試しが強制終了しても止まる。
"""

import datetime
import fcntl
import json
import os
import pwd
import shutil
import signal
import subprocess
import sys
import tempfile
import time

APP = "dev.garenne.phone"
# 試しの中のコマンドに渡す印(端末の番号と、何回目か)。env.sh は GARENNE_* を消すので、頭を変える
TURN = "IOS_SIM_TURN"
IDLE = 600


def xcrun():
    # 列に並び直したあとで、元の環境を戻してから読む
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
            if state == "Booted":
                ctl("shutdown", udid, check=False)
            # 次に使うものが、終わりかけの番を見て、番を立てずに済ませないように、使う鍵を持ったまま番をやめる
            mine.close()
            return


def spawn_watch():
    # 段の印を持つと、段の終わりに一緒に止められ、シミュレーターだけが残る
    keep = ("HOME", "PATH", "TMPDIR", "USER", "GARENNE_FAKE_XCRUN", "GARENNE_FAKE_SIM_STATE", "DEVELOPER_DIR", "FAKE_DIR")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    cmd = [sys.executable, "-I", os.path.abspath(__file__), "watch", os.environ.get("GARENNE_IOS_SIM_IDLE") or str(IDLE)]
    null = subprocess.DEVNULL
    subprocess.Popen(cmd, env=env, stdin=null, stdout=null, stderr=null, start_new_session=True)


def queued(what, argv):
    """garenne の「重い」の列の中で、自分を流し直す"""
    garenne = shutil.which("garenne")
    if not garenne:
        die("garenne が無いので、列に並べない。列の外では、シミュレーターを使わない")
    env = dict(os.environ)
    # 置き場の本体の列でなく、この Mac の本体の列に並ぶ。中のコマンドには、元の環境を渡す
    if "/gv." in env.get("GARENNE_CORE_SOCK", ""):
        env = {k: v for k, v in env.items() if not k.startswith(("GARENNE_", "XDG_")) or k.startswith(("GARENNE_QUEUE_", "GARENNE_FAKE_"))}
    fd, saved = tempfile.mkstemp(prefix="ios-sim-env-")
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(dict(os.environ), f)
    cmd = [garenne, "queue", "run", "--", sys.executable, "-I", os.path.abspath(__file__), "inner", saved, what, *argv]
    # exec すると、列に並べずに終わったときに、控えが残る
    r = subprocess.Popen(cmd, env=env)
    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, lambda n, _: r.send_signal(n))
    code = r.wait()
    if os.path.exists(saved):
        os.unlink(saved)
    sys.exit(code if code >= 0 else 128 - code)


def inner(saved, what, argv):
    weight = os.environ.get("GARENNE_QUEUE_WEIGHT")
    with open(saved, encoding="utf-8") as f:
        env = json.load(f)
    os.unlink(saved)
    if weight != "heavy":
        die("「重い」の列に並べなかった(garenne が古いか、本体が動いていない)。列の外では、シミュレーターを使わない")
    for k in ("GARENNE_QUEUE_HELD", "GARENNE_QUEUE_WEIGHT"):
        env[k] = os.environ[k]
    os.environ.clear()
    os.environ.update(env)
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
    if state != "Booted":
        ctl("bootstatus", udid, "-b")
    wipe(udid)
    turn = f"{udid} {os.getpid()}-{int(began)}"
    write("turn", turn)
    ready = time.time()
    try:
        return subprocess.run(argv, env={**os.environ, TURN: turn}).returncode
    finally:
        write("turn", "")
        write("used", "")
        # 立てるのと使い回すのとで、どれだけ違うかを、後で比べられるように残す
        line = {"at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"), "was": was}
        line |= {"ready_s": round(ready - began, 1), "used_s": round(time.time() - ready, 1)}
        line |= {"load_before": before, "load_after": load()}
        with open(path("uses.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(line) + "\n")
        wipe(udid)


def mine():
    """試しの中から:使ってよい端末の番号。試しが終わったあとに残った子は断る"""
    turn = os.environ.get(TURN, "")
    if not turn:
        die("scripts/ios.sh sim with <コマンド…> の中で使う")
    if turn != read("turn"):
        die("この試しは、もう終わっている")
    print(turn.split()[0])


def main():
    what, argv = (sys.argv[1] if len(sys.argv) > 1 else ""), sys.argv[2:]
    if what == "watch":
        return watch(float(argv[0]))
    if what == "inner":
        return inner(argv[0], argv[1], argv[2:])
    if what == "id":
        return mine()
    if (what == "with" and argv) or (what == "off" and not argv):
        if os.environ.get(TURN):
            die("もうシミュレーターを使っている")
        return queued(what, argv)
    die("使い方: ios.sh sim with <コマンド…> | run <置き場> [pair] | shot <ファイル> | off")


if __name__ == "__main__":
    sys.exit(main())
