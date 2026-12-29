"""`scripts/ios.sh sim` の中身:試し用のシミュレーターを、人がよいと言ったときだけ、1台だけ立てる。

- ふだんの確かめには使わない。立ち上げるときに 100 を超えるプロセスが一度に動いて人の Mac が重くなり、中のものが落ちると、人の
  画面に知らせの窓が出る。人がよいと言った、その言葉を GARENNE_IOS_SIM_SAID に入れたときだけ立てる。
- いつも garenne の「重い」の列で待ってから使う。使うあいだは、この Mac に1つだけの鍵(flock)も持つ。列が並べて流しても、
  重ならない。鍵は、持ち主が強制終了しても外れる。
- 中で落ちた記録が出たら、すぐに端末を止めて、試しを落とす。
- 使い終わったら、その場で止める。試しが強制終了したときは、番(watch)が止める。
- 使うのは、自分で作って番号を控えた1台だけ。名前では選ばない(人のものを触らないように)。
- 中の優先度は下げない(遅くなりすぎて、立ち上がりの遅いアプリを iOS が落とし、知らせの窓が出た)。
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
import threading
import time

APP = "dev.garenne.phone"
# 試しの中のコマンドに渡す印(端末の番号と、何回目か)。env.sh は GARENNE_* を消すので、頭を変える
TURN = "IOS_SIM_TURN"


def xcrun():
    return os.environ.get("GARENNE_FAKE_XCRUN") or "/usr/bin/xcrun"


def state_dir():
    # 試しの置き場の env.sh は HOME も XDG も替えうるので、いつも同じ所にする
    home = pwd.getpwuid(os.getuid()).pw_dir
    return os.environ.get("GARENNE_FAKE_SIM_STATE") or f"{home}/.local/state/garenne/ios-sim"


def die(why):
    sys.exit(f"ios.sh sim: {why}")


def marked():
    # 本体が、列の外から立てたものと見分ける印(crates/garenne/src/windows.rs)
    return {**os.environ, "IOS_SIM_OK": "1"}


# 立ち上げたあとの準備と後始末のあいだ、端末の中で落ちたものを見る相手(端末の番号と、見始めた時刻)
WATCHING = []


def ctl(*args, check=True, alone=False):
    """simctl を流す。`alone` は、端末を止めるときのように、落ちたものを見ずに流すもの"""
    with tempfile.TemporaryFile("w+") as out:
        r = subprocess.Popen([xcrun(), "simctl", *args], stdout=out, stderr=subprocess.STDOUT, env=marked())
        until = time.time() + 60
        while r.poll() is None:
            if time.time() > until:
                r.kill()
                r.wait()
                break
            if WATCHING and not alone:
                try:
                    check_crash(*WATCHING)
                except SystemExit:
                    r.kill()
                    raise
            time.sleep(0.05)
        out.seek(0)
        text = out.read()
    if check and r.returncode != 0:
        die(f"simctl {args[0]} が失敗した: {text.strip()[:300]}")
    return subprocess.CompletedProcess(args, r.returncode, text)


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


# 立ち上げを待つ長さ(秒)
BOOT_LIMIT = float(os.environ.get("GARENNE_FAKE_BOOT_LIMIT") or 180)

# 中の、試しに要らないもの。立ち上げのときに一度に動いて重く、落ちると人の画面に知らせの窓が出る。切ったことは、端末に残る
NEEDLESS = """
com.apple.intelligencetasksd com.apple.generativeexperiencesd com.apple.intelligenceplatformd
com.apple.siriactionsd com.apple.siriinferenced com.apple.siriknowledged com.apple.assistantd com.apple.suggestd
com.apple.geoanalyticsd com.apple.routined com.apple.swcd com.apple.SettingsSearchReindexService
com.apple.calaccessd com.apple.remindd com.apple.photoanalysisd com.apple.mediaanalysisd com.apple.healthd
com.apple.newsd com.apple.weatherd com.apple.chronod com.apple.PosterBoard com.apple.spotlightknowledged
""".split()


def reports():
    home = pwd.getpwuid(os.getuid()).pw_dir
    return os.environ.get("GARENNE_FAKE_REPORTS") or f"{home}/Library/Logs/DiagnosticReports"


def crashed(udid, since):
    """`since` のあとに、この端末の中で落ちたものの名前(人のものや、ほかの端末のものは見ない)"""
    names = []
    try:
        files = [f for f in os.scandir(reports()) if f.name.endswith(".ips")]
    except FileNotFoundError:
        return names
    for f in files:
        try:
            if f.stat().st_mtime < since:
                continue
            with open(f.path, encoding="utf-8", errors="replace") as r:
                if udid in r.read():
                    names.append(f.name.split("-20")[0])
        except OSError:
            continue
    return names


def quiet(udid):
    """要らないものを切る"""
    for name in NEEDLESS:
        ctl("spawn", udid, "launchctl", "disable", f"system/{name}", check=False)
        ctl("spawn", udid, "launchctl", "bootout", f"system/{name}", check=False)


def guarded(udid, since, run):
    """`run` を流すあいだ、端末の中で何か落ちたら、端末を止めて試しを落とす(次の知らせの窓を出させない)"""
    try:
        return watched(udid, since, run)
    except BaseException:
        # 自分が止められたときも、流しているものを残さない
        if run.poll() is None:
            try:
                os.killpg(run.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        raise


def check_crash(udid, since, run=None):
    """中で落ちたものがあれば、端末を止めて試しを落とす"""
    names = crashed(udid, since)
    if not names:
        return
    ctl("shutdown", udid, check=False, alone=True)
    # 試しが立てた子も、まとめて止める
    for sig in (signal.SIGTERM, signal.SIGKILL) if run else ():
        try:
            os.killpg(run.pid, sig)
            run.wait(5)
        except (ProcessLookupError, PermissionError):
            # もう終わっている(macOS は、終わって回収待ちのものだけの組に EPERM を返す)
            break
        except subprocess.TimeoutExpired:
            pass
    why = "・".join(names)
    die(f"端末の中で落ちたものがあり、人の画面に知らせが出たかもしれないので、端末を止めた({why})。流し直さず、窓口に上げる")


def watched(udid, since, run):
    while run.poll() is None:
        check_crash(udid, since, run)
        time.sleep(0.5)
    # 終わりぎわに落ちたものの記録は、少し遅れて出る
    time.sleep(1)
    check_crash(udid, since)
    return run.returncode


def watch():
    """使っているものがいなくなったら、端末を止める。使い終わったものが自分で止めていれば(busy が空なら)、すぐにやめる。強制終了
    したときは、頼みかけの立ち上げがあとから効くことがあるので、しばらく見続ける"""
    until = None
    write("watching", read("busy"))
    while True:
        time.sleep(1)
        using = lock("lock", wait=False)
        if using is None:
            continue
        with using:
            if not read("busy"):
                return
            until = until or time.time() + BOOT_LIMIT + 60
            try:
                udid, state = ours()
                if state not in ("", "Shutdown"):
                    ctl("shutdown", udid, check=False, alone=True)
                elif time.time() > until:
                    write("busy", "")
                    return
            except (SystemExit, OSError, ValueError, subprocess.SubprocessError):
                # 一覧を読めなければ、また見に来る
                continue


def spawn_watch():
    """番を立てる。頼んだ側の子孫のままだと、段やセッションの終わりに一緒に止められ、シミュレーターだけが残るので、間の
    プロセスをすぐに終わらせて切り離す"""
    keep = ("HOME", "PATH", "TMPDIR", "USER", "GARENNE_FAKE_XCRUN", "GARENNE_FAKE_SIM_STATE", "DEVELOPER_DIR", "FAKE_DIR")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    cmd = [sys.executable, "-I", os.path.abspath(__file__), "watch"]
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
    said = (os.environ.get("GARENNE_IOS_SIM_SAID") or "").strip()
    # 印としての値(1 や true)でなく、人の言葉を入れてもらう。「いいよ」「OK」のように短くてよい
    if what == "with" and (not said or said.isdigit() or said.lower() in ("true", "yes", "y", "on")):
        die(
            "シミュレーターは、ふだんの確かめに使わない(人の Mac が重くなり、中のものが落ちると窓が出る)。流れは scripts/ios.sh check の試験で、"
            "見た目と動きは人の iPhone で確かめる。どうしても要るなら、窓口から人に聞き、よいと言われた言葉をそのまま GARENNE_IOS_SIM_SAID に入れる"
        )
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
            write("busy", "")
            return 0
        return session(argv)


def session(argv):
    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, lambda n, _: sys.exit(128 + n))
    began, before = time.time(), load()
    udid, state = settled()
    if not udid:
        udid = ctl("create", "garenne-verify", "iPhone 18 Pro").stdout.strip()
        write("udid", udid)
    # 立ち上げる前に番を立てる(立ち上げている途中で強制終了されても、止まるように)
    if read("busy"):
        # 前の頼みかけの立ち上げが、あとから効くかもしれない。上書きすると、それを見ている番が、見るのをやめる
        die("前に強制終了した試しの後始末が、まだ終わっていない。5分待つか、scripts/ios.sh sim off で止める")
    write("busy", str(os.getpid()))
    spawn_watch()
    for _ in range(100):
        if read("watching") == read("busy"):
            break
        time.sleep(0.1)
    else:
        write("busy", "")
        die("止める番を立てられないので、シミュレーターを立てない")
    if state != "Booted":
        # 立ち上げが長引くだけでも、人の Mac が重い
        cmd, null = [xcrun(), "simctl", "bootstatus", udid, "-b"], subprocess.DEVNULL
        boot = subprocess.Popen(cmd, env=marked(), stdout=null, stderr=null, start_new_session=True)
        late = threading.Timer(BOOT_LIMIT, boot.kill)
        late.start()
        try:
            code = guarded(udid, began, boot)
        finally:
            late.cancel()
        if code != 0:
            ctl("shutdown", udid, check=False, alone=True)
            die("シミュレーターが立ち上がらないので、止めた")
    WATCHING[:] = [udid, began]
    if read("quiet") != udid:
        quiet(udid)
        write("quiet", udid)
    wipe(udid)
    turn = f"{udid} {os.getpid()}-{int(began)}"
    write("turn", turn)
    ready = time.time()
    try:
        return guarded(udid, began, subprocess.Popen(argv, env={**os.environ, TURN: turn}, start_new_session=True))
    finally:
        WATCHING.clear()
        write("turn", "")
        line = {"at": datetime.datetime.now().astimezone().isoformat(timespec="seconds")}
        line |= {"ready_s": round(ready - began, 1), "used_s": round(time.time() - ready, 1)}
        line["said"] = os.environ.get("GARENNE_IOS_SIM_SAID", "")
        line |= {"load_before": before, "load_after": load()}
        with open(path("uses.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(line, ensure_ascii=False) + "\n")
        ctl("shutdown", udid, check=False, alone=True)
        if settled()[1] == "Booted":
            # busy を残すので、番が止め続ける
            die("シミュレーターを止められない。番が止め続けるが、残っていれば scripts/ios.sh sim off で止める")
        write("busy", "")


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
        return watch()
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
