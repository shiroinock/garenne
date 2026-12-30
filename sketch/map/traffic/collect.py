#!/usr/bin/env python3
"""試験を流して、部品から部品へ何回呼ばれたかと、口・ファイルを通ったバイトを数え、小さな JSON にまとめる。

    PATH=$PATH:<LLVM の bin> nix develop -c python3 sketch/map/traffic/collect.py --rev HEAD --work /tmp/traffic --runs 3 -o sketch/map/traffic/garenne.json

製品のコードは変えない。測るための組み立てを --work の下に別に作る。限りは README.md の「交通の測り方」。Linux だけで動く。
"""

import argparse
import json
import os
import posixpath
import re
import signal
import struct
import subprocess
import sys
import tempfile
import time
from bisect import bisect_right
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

import source  # noqa: E402

CALLS, FLOWS = 1 << 17, 1024
HEAD = struct.Struct("<8s48sQQQQQ256s")
CALL = struct.Struct("<QQ")
FLOW = struct.Struct("<IIIIQQQQ144s")
RANGE = struct.Struct("<QQII")
NAMED = 1
UNIT, CORE, HOLDER, SCREEN = "unit", "core", "holder", "vt"
KINDS = {UNIT: "単体", CORE: "本体の統合", HOLDER: "持ち手の統合", SCREEN: "端末の統合"}
_FN = re.compile(r"\bfn\s+(\w+)")


def kind_of(src):
    """試験の種類。試験の実行ファイルの、もとのソースの場所で決める"""
    if "/tests/" not in "/" + src:
        return UNIT
    return {"garenne-pty": HOLDER, "garenne-vt": SCREEN}.get(src.split("/")[1], CORE)


# ---------------------------------------------------------------- 番地 → 関数


def test_lines(text):
    """`#[cfg(test)]` の中の行の番号"""
    clean = source.strip_rust(text)
    kept, _ = source.split_tests(clean)
    return {i for i, (a, b) in enumerate(zip(clean.split("\n"), kept.split("\n")), 1) if a.strip() and a != b}


class Sources:
    def __init__(self, root):
        self.root, self.cache = root, {}

    def get(self, path):
        if path not in self.cache:
            with open(os.path.join(self.root, path), encoding="utf-8") as f:
                text = f.read()
            self.cache[path] = (source.strip_rust(text).split("\n"), test_lines(text))
        return self.cache[path]

    def function(self, path, line):
        """その行にあるもの:(名前か None, 試験か)。名前が無いのは、クロージャと、マクロや derive の書き出したもの"""
        lines, tests = self.get(path)
        m = _FN.search(lines[line - 1]) if 0 < line <= len(lines) else None
        return (m.group(1) if m else None), line in tests or role_is_test(path)


def role_is_test(path):
    return "/tests/" in "/" + path


def functions(exe, root, sources):
    """実行ファイルの中の、リポジトリの関数 [(始まり, 終わり, 道, 行, 名前, 試験か)]"""
    syms = {}
    for ln in subprocess.run(["nm", "-S", "--defined-only", exe], check=True, capture_output=True, text=True).stdout.splitlines():
        p = ln.split()
        if len(p) == 4 and p[2] in "tTwW" and int(p[1], 16):
            syms[int(p[0], 16)] = int(p[1], 16)
    at = sorted(syms)
    ask = "".join(f"0x{a:x}\n" for a in at)
    got = subprocess.run(["llvm-symbolizer", "--obj=" + exe, "--output-style=GNU", "--no-inlines", "--functions=none"], input=ask, check=True, capture_output=True, text=True).stdout.splitlines()
    if len(got) != len(at):
        raise SystemExit(f"番地と行の数が合わない: {len(at)} と {len(got)}")
    out = []
    for a, where in zip(at, got):
        path, _, line = where.partition(" ")[0].rpartition(":")
        path = posixpath.normpath(path)
        if path.startswith(root + "/crates/") and path.endswith(".rs"):
            rel = path[len(root) + 1 :]
            line = int(line) if line.isdigit() else 0
            name, test = sources.function(rel, line)
            out.append((a, a + syms[a], rel, line, name, test))
    return out


# ---------------------------------------------------------------- 組み立てと、流すこと


def instrument(work):
    """数える部品を組み立て、それをつなぐ rustc の引数を返す"""
    shim = os.path.join(work, "libtraffic.so")
    subprocess.run(["cc", "-shared", "-fPIC", "-O2", "-fno-omit-frame-pointer", "-Wall", "-Werror", f'-DTRAFFIC_DIR="{work}"', os.path.join(HERE, "count.c"), "-o", shim], check=True)
    for d in ("maps", "raw"):
        os.makedirs(os.path.join(work, d), exist_ok=True)
    # 部品は libc より先につなぐ(同じ名前の関数が libc にもあり、先のものが使われる)
    return ["-Zinstrument-mcount", "-Cforce-frame-pointers=yes", "-Clink-dead-code=yes", "-Zpre-link-arg=-Wl,--no-as-needed", f"-Zpre-link-arg={shim}", "-Zpre-link-arg=-Wl,--as-needed", f"-Clink-arg=-Wl,-rpath,{work}", "-Clink-arg=-Wl,--build-id=sha1"]


def tabulate(root, work, exes):
    """実行ファイルごとに、番地の表を書く。({組み立ての ID: 関数の一覧}, 関数の一覧)。一覧は、どの実行ファイルでも同じもの"""
    sources, tables, table, index = Sources(root), {}, [], {}
    for exe in exes:
        rows = []
        for lo, hi, path, line, name, test in functions(exe, root, sources):
            f = (path, line, name, test)
            if f not in index:
                index[f] = len(table)
                table.append(f)
            rows.append(RANGE.pack(lo, hi, index[f], NAMED if name else 0))
        with open(os.path.join(work, "maps", build_id(exe)), "wb") as f:
            f.write(b"".join(rows))
        tables[build_id(exe)] = table
    return tables, table


def build(root, work):
    flags = " ".join(instrument(work))
    env = {**os.environ, "RUSTC_BOOTSTRAP": "1", "RUSTFLAGS": flags, "CARGO_TARGET_DIR": os.path.join(root, "target"), "CARGO_PROFILE_DEV_DEBUG": "line-tables-only", "CARGO_INCREMENTAL": "0"}
    r = subprocess.run(["cargo", "test", "--no-run", "--locked", "--workspace", "--message-format=json"], cwd=root, env=env, check=True, stdout=subprocess.PIPE, text=True)
    tests, exes = [], set()
    for ln in r.stdout.splitlines():
        m = json.loads(ln)
        if m.get("reason") == "compiler-artifact" and m.get("executable") and "/build/" not in m["executable"]:
            exes.add(m["executable"])
            if m["profile"]["test"]:
                src = posixpath.relpath(m["target"]["src_path"], root)
                tests.append((kind_of(src), src, m["executable"]))
    return sorted(tests), sorted(exes)


def build_id(exe):
    text = subprocess.run(["readelf", "-n", exe], check=True, capture_output=True, text=True).stdout
    return re.search(r"Build ID: ([0-9a-f]+)", text).group(1)[:40]


def package_dir(root, src):
    return os.path.join(root, *src.split("/")[:2])


def sweep(places):
    """試験が残していった子のうち、この道具が組み立てたものだけを止める"""
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if os.readlink(f"/proc/{pid}/exe").startswith(places):
                os.kill(int(pid), signal.SIGKILL)
        except OSError:
            pass  # もう終わったか、よその人のもの


def run(root, work, test):
    kind, src, exe = test
    env = {k: v for k, v in os.environ.items() if k in ("PATH", "HOME", "LANG", "LD_LIBRARY_PATH", "LIBGHOSTTY_VT_LIB")}
    env["CARGO_MANIFEST_DIR"] = package_dir(root, src)
    began = time.time()
    # 一時の場所は短く(Unix ソケットの道は 108 字まで)。出力はファイルへ(残った子がパイプを握ると、待ちが終わらない)
    with tempfile.TemporaryDirectory(prefix="gt-", dir="/tmp", ignore_cleanup_errors=True) as tmp, open(os.path.join(work, "output.log"), "w+", encoding="utf-8") as log:
        env["TMPDIR"] = tmp
        subprocess.run([exe], cwd=package_dir(root, src), env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        sweep((tmp + "/", root + "/"))
        log.seek(0)
        text = log.read()
    tail = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed", text)
    ok, failed = map(int, tail[-1]) if tail else (0, 1)
    print(f"  {KINDS[kind]} {src}: 通った {ok}・落ちた {failed}({time.time() - began:.0f}秒)", file=sys.stderr, flush=True)
    if failed:
        with open(os.path.join(work, "failed.log"), "a", encoding="utf-8") as f:
            f.write(text)
    return ok, failed


# ---------------------------------------------------------------- 集める


def pattern(path):
    """ファイルの道を、置き場の中での役に直す。試験ごとに違う所(一時の場所・ID・数)は残さない"""
    m = re.search(r"/(?:data|state)/(.+)$", path)
    if not m:
        return None
    top, *rest = m.group(1).removesuffix(" (deleted)").split("/")
    top = re.sub(r"\.tmp[\d-]*$", "", re.sub(r"-[a-z0-9]{8}(?=\.|$)", "-*", top))
    if not re.fullmatch(r"[a-z][a-z_*.-]{1,23}", top):
        return "*"
    out = [top]
    for i, p in enumerate(rest):
        # ID やセッションの名前になりうるものは、拡張子だけを残す
        stem, dot, ext = p.partition(".")
        keep = i == len(rest) - 1 and top == "tasks" and re.fullmatch(r"[a-z_]{3,16}", stem)
        out.append((stem if keep else "*") + (dot + ext if re.fullmatch(r"jsonl?|toml|txt|md", ext) else ""))
    return "/".join(out)


def mouth(path):
    return {"core.sock": "core", "pty.sock": "holder"}.get(posixpath.basename(path))


def read_raw(path):
    with open(path, "rb") as f:
        blob = f.read()
    if len(blob) < HEAD.size or not blob.startswith(b"TRAFFIC1"):
        return None
    _, build, _, _, lost, orphans, untabled, _ = HEAD.unpack_from(blob)
    calls = [(k, n) for k, n in CALL.iter_unpack(blob[HEAD.size : HEAD.size + CALLS * CALL.size]) if k]
    flows = [r for r in FLOW.iter_unpack(blob[HEAD.size + CALLS * CALL.size :][: FLOWS * FLOW.size]) if r[0]]
    return build.split(b"\0")[0].decode(), lost, orphans, untabled, calls, flows


def gather(raw, tables):
    """1回ぶんの生の記録を足し合わせる"""
    calls, flows, odd = Counter(), defaultdict(lambda: [0, 0, 0, 0]), Counter()
    for name in sorted(os.listdir(raw)):
        got = read_raw(os.path.join(raw, name))
        if not got:
            odd["読めない記録"] += 1
            continue
        build, lost, orphans, untabled, cs, fs = got
        odd["processes"] += 1
        odd["lost"] += lost
        odd["orphans"] += orphans
        odd["untabled"] += untabled
        table = tables.get(build)
        if table is None:
            continue
        for key, n in cs:
            who = key >> 32
            calls[(table[who - 1] if who else None, table[(key & 0xFFFFFFFF) - 1])] += n
        for _, who, d, side, n, size, lines, most, path in fs:
            path = path.split(b"\0")[0].decode("utf-8", "replace")
            what = mouth(path) if side else pattern(path)
            if what:
                f = flows[(table[who], d, side, what)]
                f[0] += n
                f[1] += size
                f[2] += lines
                f[3] = max(f[3], most)
    return calls, flows, odd


def summarize(rounds, table, meta):
    """[(種類, 何回めか, 呼ばれた回数, 流れ, はみ出し)] を、書き出す形にまとめる"""
    runs = 1 + max(r[1] for r in rounds)
    kinds = [k for k in KINDS if any(r[0] == k for r in rounds)]
    side = lambda f: (f[0], f[3])  # (道, 試験か)
    roads = defaultdict(lambda: defaultdict(lambda: [0] * runs))
    seen = defaultdict(lambda: defaultdict(set))  # 道 → 種類 → 通った関数
    names = defaultdict(Counter)
    inner = defaultdict(lambda: defaultdict(lambda: [0] * runs))
    unknown = defaultdict(lambda: defaultdict(lambda: [0] * runs))
    streams = defaultdict(lambda: defaultdict(lambda: [[0, 0, 0, 0] for _ in range(runs)]))
    for kind, i, calls, flows, _ in rounds:
        for (a, b), n in calls.items():
            if b[3]:
                continue  # 試験の中の関数は、数える相手にしない
            seen[b[0]][kind].add(b[1:3])
            if a is None:
                unknown[b[0]][kind][i] += n
            elif side(a) == side(b):
                inner[b[0]][kind][i] += n
            else:
                roads[(*side(a), b[0])][kind][i] += n
                names[(*side(a), b[0])][b[2]] += n
        for (who, d, s, what), v in flows.items():
            got = streams[(*side(who), d, s, what)][kind][i]
            for k in range(3):
                got[k] += v[k]
            got[3] = max(got[3], v[3])
    every = defaultdict(set)
    for f in table:
        if f[2] and not f[3]:
            every[f[0]].add(f[1:3])
    per = lambda v: [v[k] if k in v else 0 for k in kinds]
    return {
        "format": 1,
        **meta,
        "kinds": [{"key": k, "title": KINDS[k], "tests": sum(r[4]["tests"] for r in rounds if r[0] == k) // runs, "processes": [sum(r[4]["processes"] for r in rounds if r[0] == k and r[1] == i) for i in range(runs)]} for k in kinds],
        "runs": runs,
        "odd": {x: sum(r[4][x] for r in rounds) for x in ("lost", "orphans", "untabled", "failed")},
        # 建物ごと:[道, 名前のある関数の数, 種類ごとの通った関数の数, どれかで通った数, 種類ごとの中の呼び出し, 種類ごとの呼び手の分からない呼び出し]
        "files": [
            [p, len(every[p]), [len(seen[p][k]) for k in kinds], len(set().union(*seen[p].values())) if seen[p] else 0, per(inner[p]), per(unknown[p])]
            for p in sorted(every)
        ],
        # 道ごと:[呼ぶ側, 試験からか, 呼ばれる側, 種類ごとの[回ごとの回数], よく呼ばれた名前]
        "roads": [[a, int(t), b, per(v), [n for n, _ in sorted(names[(a, t, b)].items(), key=lambda x: (-x[1], x[0]))[:3]]] for (a, t, b), v in sorted(roads.items())],
        # 流れごと:[読み書きした所, 試験か, 0 読む 1 書く, 0 ファイル 1 待つ側 2 つなぐ側, 口かファイル, 種類ごとの[回ごとの[回数, バイト, 改行, 最大]]]
        "flows": [[a, int(t), d, s, w, per(v)] for (a, t, d, s, w), v in sorted(streams.items())],
    }


def write(data, path):
    rows = []
    for k, v in data.items():
        one = lambda x: json.dumps(x, ensure_ascii=False, separators=(",", ":"))
        rows.append(f"{one(k)}: [\n" + ",\n".join(map(one, v)) + "\n]" if isinstance(v, list) and v else f"{one(k)}: {one(v)}")
    with open(path, "w", encoding="utf-8") as f:
        f.write("{\n" + ",\n".join(rows) + "\n}\n")


def git(root, *args):
    return subprocess.run(["git", "-C", root, *args], check=True, capture_output=True, text=True).stdout.strip()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", default=".")
    ap.add_argument("--rev", default="HEAD")
    ap.add_argument("--work", required=True, help="チェックアウト・組み立て・生の記録の置き場(リポジトリの外。10 GB ほど使う)")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("-o", "--out", required=True)
    a = ap.parse_args()
    work = os.path.realpath(a.work)
    root = os.path.join(work, "src")  # 人のチェックアウトと target には触らない
    sha = git(a.repo, "rev-parse", "--verify", a.rev + "^{commit}")
    if not os.path.isdir(root):
        os.makedirs(work, exist_ok=True)
        git(a.repo, "worktree", "add", "--detach", root, sha)
    if git(root, "rev-parse", "HEAD") != sha or git(root, "status", "--porcelain"):
        raise SystemExit(f"{root} が、測るコミットのままでない。git worktree remove で消してから流し直す")
    # 裏で流すと、割り込みが「無視」のまま子に渡り、割り込みを見る試験が終わらない。ふつうに戻しておく
    signal.signal(signal.SIGINT, signal.default_int_handler)
    tests, exes = build(root, work)
    tables, table = tabulate(root, work, exes)
    raw = os.path.join(work, "raw")
    rounds = []
    for i in range(a.runs):
        for test in tests:
            for n in os.listdir(raw):
                os.unlink(os.path.join(raw, n))
            ok, failed = run(root, work, test)
            calls, flows, odd = gather(raw, tables)
            odd["tests"], odd["failed"] = ok, failed
            print("   ", dict(odd), sum(calls.values()), file=sys.stderr, flush=True)
            rounds.append((test[0], i, calls, flows, odd))
    rust = subprocess.run(["rustc", "--version"], capture_output=True, text=True).stdout.split()[1]
    write(summarize(rounds, table, {"commit": sha, "crates": git(root, "rev-parse", "HEAD:crates"), "rustc": rust}), a.out)


if __name__ == "__main__":
    main()
