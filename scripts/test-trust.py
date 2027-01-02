#!/usr/bin/env python3
"""テストをどれだけ信頼できるかを、数で出す(測るだけで、何も止めない)

    test-trust.py fetch  <フォルダ> [--repo o/r] [--last 100]     GitHub の CI の一覧とログを取る(gh を使う。main は push の回だけ)
    test-trust.py repeat <フォルダ> --times 20 [--at-once 1] [--label 空き] -- <コマンド>
                                                                  同じ中身で、テストをくり返す
    test-trust.py report [--runs <フォルダ>]... [--mutants <mutants.out>]... [--escapes <JSON>]
                         [--lines <TOML>] [--json <書き先>]       表を出す。JSON にも書く

fetch は、100 回分で GitHub の API を約 3000 回使う(上限は、人ごとに1時間 5000 回で、ほかの gh と分け合う)。同じフォルダに取れば、
前に取ったものは取り直さない。上限に達したら、そこで止まる

渡すもの(どれも無くてよい。無いものの数は「分からない」になる)
- --runs:fetch か repeat が作ったフォルダ。中の runs.json は
  {"runs": [{"id", "kind": "main|pr|repeat", "label", "system", "tree", "conclusion": "success|failure|cancelled", "log", "at"}]}
  (時間切れで止まったものは cancelled にせず、"why" を付ける。テストの結果を読まないジョブは "only_result": true、取れなかったものは "why" にわけ)
  なので、よそで取ったログからも作れる(log は、フォルダからの場所。tree は、テストした commit の tree)
- --mutants:cargo-mutants の出力のフォルダ(mutants.out)。同じ間違いを2度測ったら、気付いたほうを数える
- --escapes:main に入ったあとで見つかった不具合を、人が拾った一覧。
  {"prs_looked": 100, "found": [{"pr": 1, "what": "…", "why": "テストが無い"}]}
- --lines:数ごとの線。書ける名前は、JSON の numbers と同じ
  [flaky_tests]
  max = 0
  [repeats]
  min = 20

数え方
- 揺れ:同じ中身(tree)・同じ種類の機械で、落ちも通りもしたテスト
- 中身が変わってから落ちて、同じ中身で通ったことの無いもの(直す前の不具合かもしれないもの)は、揺れと言わず別に数える
- 流さなかったテスト(ignored)は、通ったとも落ちたとも数えない
- 読めないログが1つでもあれば、揺れの数は「分からない」。見えた分だけを、途中の数として添える
- 落ちた回のログは、落ちたわけが読めたときだけ、読めたとする。途中で切れてよいのは、別のパッケージが落ちて止められたときと、
  次の push などで止められた PR のジョブ(cancelled。落ちたテストが見えているものだけを、fetch が残す)だけ
- 1つのログの中で、同じテストの結果が食い違ったら、読めないログとする(くり返すなら、1回を1つのログにする)
- アプリのジョブ(apps)は、テストごとの結果を読まない。落ちたかどうかだけを数える
- CI の失敗の種類は、1つのログから読めることだけで分ける。リリース用のビルドで止まると、テスト用のビルドは動かないので、
  「リリース用でだけ起きる失敗」は、多くても release_build の数まで、としか言えない
- 線のどれか1つでも、分からないか、満たさなければ、全体も満たさない
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

UNKNOWN = "分からない"
MET, NOT_MET = "満たす", "満たさない"

# --- ログを読む ---

# 色の印。GitHub の macOS のログでは、頭の ESC が落ちて「ok(B」になっている
ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]|\x1b?\(B(?=\W|$)")
STAMP = re.compile(r"^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ")
# リリース用のビルドをしないパッケージ(flake.nix。PR の CI は、これだけを流す)
TESTS_ONLY = {"garenne-tested"}
# nix flake check は、流しているパッケージの名前を行の頭に付ける
PACKAGE = re.compile(r"^([\w-]+)> ?")
RUNNING = re.compile(r"^\s*Running (?:unittests )?(\S+) \(\S*?([^/\s]+)-[0-9a-f]+\)")
DOC = re.compile(r"^\s*Doc-tests (\S+)")
COUNT = re.compile(r"^running (\d+) tests?$")
TEST = re.compile(r"^test (.+?) \.\.\. (ok|FAILED|ignored)\b[^<]*(?:<([\d.]+)s>)?")
RESULT = re.compile(
    r"^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;.*?(?:finished in ([\d.]+)s)?$"
)
PANIC = re.compile(r"^thread '(.+?)' (?:\(\d+\) )?panicked at (\S+?):?$")
FINISHED = re.compile(r"^\s*Finished `(\w+)` profile")
NOT_BUILT = re.compile(r"^error: could not compile `[^`]+` \((.+?)\)")
NOT_MADE = re.compile(r"Cannot build '/nix/store/[0-9a-z]+-([^']+)\.drv'")
WAITED = re.compile(r"dependenc(?:y|ies) failed")
OUTSIDE = re.compile(r"unable to download|cannot download|lost communication|No space left on device|HTTP error 5\d\d")
OUTCOME = {"ok": "pass", "FAILED": "fail", "ignored": "ignored"}


class Log:
    """1つのログ。why があれば、読めなかった(通ったとは数えない)"""

    def __init__(self):
        self.docs_only = False
        self.tests = {}  # 名前 → pass / fail / ignored
        self.seconds = {}  # 名前 → 秒(--report-time を付けて流したときだけ)
        self.suites = {}  # テストの組 → 秒
        self.panics = {}  # 名前 → (場所, 文)
        self.why = None
        self.failed_as = None  # 落ちた回だけ。FAILURES のどれか


FAILURES = {
    "test": "テストの失敗",
    "test_build": "テスト用のビルドの失敗",
    "release_build": "リリース用のビルドの途中の失敗(テスト用でも起きるかは、このログからは分からない)",
    "apps": "アプリのジョブの失敗(ビルドかテストかは、分けていない)",
    "outside": "環境(取りに行けない・runner が止まる、など)",
    "other": "ほか(テストとビルドのほかの検査か、わけが分からないもの)",
}


def gone_wrong_outside(text):
    """通信などの失敗で落ちたか。取り直すと言っている行は、そのあと済んだかもしれないので数えない"""
    return any(OUTSIDE.search(line) and "retrying" not in line for line in text.splitlines())


def unbuilt(text):
    """nix が、自分のせいで組み立たなかったと言うもの(ほかを待っていて作れなかっただけのものは除く)の名前"""
    lines, out = text.splitlines(), set()
    for i, line in enumerate(lines):
        # わけ(Reason)は、同じ行か次の行にある
        if (m := NOT_MADE.search(line)) and not WAITED.search(" ".join(lines[i : i + 2])):
            out.add(re.sub(r"-\d[\w.]*$", "", m.group(1)))
    return out


def read_log(text, conclusion, *, pr=False):
    log = Log()
    target, suites = {}, {}  # どちらも、パッケージごと
    cut, wrong = {}, []  # 途中で終わった組(パッケージ → 組)と、どんなときも読めたことにしない食い違い
    told = None  # 直前の行が panic の場所なら、そのテスト
    red = set()  # テストの落ちたパッケージ
    released, broke = set(), None  # リリース用のビルドが済んだパッケージと、はじめに組み立たなかった所

    def close(package):
        s = suites.pop(package, None)
        if s:
            cut[package] = s["target"]

    for raw in text.splitlines():
        line = ANSI.sub("", STAMP.sub("", raw)).rstrip()
        if pr and conclusion == "success" and line == "garenne-ci-scope: docs":
            log.docs_only = True
        m = PACKAGE.match(line)
        package = m.group(1) if m else ""
        line = line[m.end() :] if m else line
        if told:
            log.panics[told] = (log.panics[told][0], line.strip()[:200])
            told = None
        if (m := FINISHED.match(line)) and m.group(1) == "release":
            released.add(package)
        elif not broke and NOT_BUILT.match(line):
            # パッケージの名前が付かないのは、cargo test を直に流したとき
            tests_only = not package or package in TESTS_ONLY
            broke = ("test_build" if tests_only or package in released else "release_build", package)
        if m := RUNNING.match(line):
            close(package)
            # 同じ src/lib.rs でも crate で分ける。tests/ は、どのパッケージから流しても同じ名前にする
            target[package] = m.group(2) + ("" if m.group(1).startswith("src/lib") else f"({m.group(1)})")
        elif m := DOC.match(line):
            close(package)
            target[package] = f"doc({m.group(1)})"
        elif m := COUNT.match(line):
            close(package)
            suites[package] = {"target": target.get(package, "?"), "want": int(m.group(1)), "seen": Counter()}
        elif m := TEST.match(line):
            s = suites.get(package)
            if not s:
                continue
            name = f"{s['target']}::{m.group(1).removesuffix(' - should panic')}"
            if log.tests.setdefault(name, OUTCOME[m.group(2)]) != OUTCOME[m.group(2)]:
                wrong.append(f"{name} の結果が、1つのログの中で食い違う")
                if m.group(2) == "FAILED":
                    log.tests[name] = "fail"
            if m.group(2) == "FAILED":
                red.add(package)
            s["seen"][OUTCOME[m.group(2)]] += 1
            if m.group(3):
                log.seconds[name] = float(m.group(3))
        elif m := RESULT.match(line):
            s = suites.pop(package, None)
            if not s:
                continue
            told_counts = dict(zip(("pass", "fail", "ignored"), map(int, m.group(1, 2, 3))))
            if sum(told_counts.values()) != s["want"] or any(s["seen"][k] != n for k, n in told_counts.items()):
                wrong.append(f"{s['target']} の、テストごとの行と合計が合わない")
            if m.group(4) and s["want"]:
                log.suites[s["target"]] = float(m.group(4))
        elif m := PANIC.match(line):
            told = m.group(1)
            log.panics[told] = (m.group(2), "")
    for package in list(suites):
        close(package)

    # A marker must never hide actual results or an incomplete suite.
    if log.docs_only and not (log.tests or cut or wrong or target):
        return log
    log.docs_only = False
    failed = "fail" in log.tests.values()
    unmade = unbuilt(text)
    if conclusion != "success":
        log.failed_as = "test" if failed else broke[0] if broke else "outside" if gone_wrong_outside(text) else "other"
        # nix は、1つ落ちると、並べて流していた別のパッケージを途中で止める。自分が落ちて切れたものは、読めていない
        guilty = red | unmade | ({broke[1]} if broke else set())
        # 次の push などで止められたジョブは、切れていて正しい(fetch が残すのは、落ちたテストの見えているものだけ)
        cut = {p: t for p, t in cut.items() if not (guilty - {p}) and conclusion != "cancelled"}
    if not text.strip():
        log.why = "空"
    elif wrong or cut:
        log.why = "、".join(wrong + [f"{t} の途中で切れている" for t in cut.values()])
    elif conclusion == "success" and failed:
        log.why = "通ったはずなのに、落ちたテストがある"
    elif conclusion == "success" and not log.tests:
        log.why = "テストの結果が1つも無い"
    elif conclusion != "success" and log.failed_as == "other" and not unmade:
        log.why = "落ちたわけが読めない"
    return log


def load_runs(folders):
    """フォルダの中の runs.json とログを読む。(1回分の説明, Log) の並び。期間の重なるフォルダを渡しても、同じジョブは1度だけ"""
    out, ids = [], set()
    for folder in dict.fromkeys(Path(f).resolve() for f in folders):
        for run in json.loads((folder / "runs.json").read_text())["runs"]:
            if run.get("kind") != "repeat":
                if run["id"] in ids:
                    continue
                ids.add(run["id"])
            red = run.get("conclusion") != "success"
            log = Log()
            if run.get("only_result"):
                log.failed_as = "apps" if red else None
            elif run.get("why"):
                log.why = run["why"]
            else:
                try:
                    text = (folder / run["log"]).read_text(errors="replace")
                    log = read_log(text, run.get("conclusion"), pr=run.get("kind") == "pr")
                except (OSError, KeyError, TypeError):
                    log.why, log.failed_as = "ログが無い", "other" if red else None
                if not run.get("tree") and not log.why and not log.docs_only:
                    log.why = "どの中身をテストしたか分からない"
            out.append((run, log))
    return out


# --- 数える ---


def flakes(runs):
    """揺れたテスト・変わってから落ちたテスト・比べられたテスト・流したことの無いテスト"""
    seen = defaultdict(lambda: defaultdict(Counter))
    skipped, ran = set(), set()
    for run, log in runs:
        # 読めなかったログの中に、通ったと書いてある行があっても、使わない。落ちた行だけは、落ちたことの跡なので使う
        for name, how in log.tests.items():
            if log.why and how != "fail":
                continue
            if how == "ignored":
                skipped.add(name)
                continue
            ran.add(name)
            seen[name][(run.get("tree"), run.get("system"))][how] += 1
    flaky, changed, compared = {}, {}, set()
    for name, places in seen.items():
        for (tree, _), c in places.items():
            if tree and c["pass"] + c["fail"] > 1:
                compared.add(name)
        mixed = [c for (tree, _), c in places.items() if tree and c["pass"] and c["fail"]]
        only = [c for (tree, _), c in places.items() if c["fail"] and not (tree and c["pass"])]
        if mixed:
            flaky[name] = {"fail": sum(c["fail"] for c in mixed), "runs": sum(c.total() for c in mixed)}
        if only:
            changed[name] = {"fail": sum(c["fail"] for c in only)}
    return flaky, changed, compared, skipped - ran


def failures(runs):
    """落ちたジョブの数を、main・pr・くり返しごとに、種類で分ける"""
    out = defaultdict(Counter)
    for run, log in runs:
        out[run.get("kind")]["jobs"] += 1
        if log.failed_as:
            out[run.get("kind")][log.failed_as] += 1
    return {k: dict(v) for k, v in out.items()}


def panics_of(runs, name):
    short = name.split("::", 1)[1]
    where = Counter()
    for _, log in runs:
        if log.tests.get(name) == "fail":
            where[log.panics.get(short, (UNKNOWN, ""))] += 1
    return [{"at": at, "said": said, "times": n} for (at, said), n in where.most_common()]


MUTANT = {"CaughtMutant": "caught", "MissedMutant": "missed", "Timeout": "timeout", "Unviable": "unviable"}


def load_mutants(folders):
    """わざと入れた間違いの結果。読めなければ why

    同じ間違いが2つのフォルダにあれば、気付いたほうを採る(軽いテストで見逃したものだけを、重いテストで見直せるように)"""
    made, ended, why = {}, {}, None
    better = ("missed", "timeout", "caught")
    for folder in folders:
        folder = Path(folder)
        try:
            listed = json.loads((folder / "mutants.json").read_text())
            done = json.loads((folder / "outcomes.json").read_text())["outcomes"]
        except (OSError, ValueError, KeyError) as e:
            why = f"{folder} を読めない({type(e).__name__})"
            continue
        made |= {m["name"]: m["file"] for m in listed}
        measured = 0
        for o in done:
            if o["scenario"] == "Baseline":
                if o["summary"] != "Success":
                    why = "間違いを入れる前から、テストが落ちる"
                continue
            m, how = o["scenario"]["Mutant"], MUTANT.get(o["summary"])
            if not how:
                why = f"知らない結果 {o['summary']}"
                continue
            measured += 1
            made[m["name"]] = m["file"]
            old = ended.get(m["name"])
            if old not in better or how in better and better.index(how) > better.index(old):
                ended[m["name"]] = how
        if not measured:
            why = "1つも測れていない"
    if not folders:
        why = "渡されていない"
    files = defaultdict(Counter)
    for name, file in made.items():
        files[file]["made"] += 1
        if name in ended:
            files[file][ended[name]] += 1
    return files, [n for n, how in ended.items() if how == "missed"], why


def number(value, unit="", why=None, seen=None):
    """why があれば、値は「分からない」。seen は、見えた分だけの途中の数"""
    return {"value": None if why else value, "unit": unit} | ({"why": why} if why else {}) | (
        {"seen": seen} if why and seen is not None else {}
    )


def rate(part, whole):
    return part / whole if whole else None


def measure(runs, mutants, escapes):
    """全部の数と、その内訳"""
    files, missed, mutants_why = mutants
    docs = {r["id"].split("/")[0] for r, log in runs if log.docs_only}
    runs = [(r, log) for r, log in runs if not log.docs_only]
    flaky, changed, compared, never = flakes(runs)
    unread = [{"id": r.get("id"), "why": log.why} for r, log in runs if log.why]
    why = "渡されていない" if not runs else f"読めないログが {len(unread)} 件ある" if unread else None
    alone = why or (None if compared else "同じ中身で2回流したテストが無い")
    ci = [(r, log) for r, log in runs if r.get("kind") == "main"]
    ci_ids = {r["id"].split("/")[0] for r, _ in ci}
    ci_failed = {r["id"].split("/")[0] for r, _ in ci if r.get("conclusion") != "success"}
    ci_red = {r["id"].split("/")[0] for r, log in ci if "fail" in log.tests.values()}
    ci_unread = [log for _, log in ci if log.why]
    ci_why = "渡されていない" if not ci else f"読めないログが {len(ci_unread)} 件ある" if ci_unread else None
    # くり返しは、いちばん少ない組の回数で見る。中身・機械・組の名前のどれかが違えば、別の組
    groups = defaultdict(list)
    for r, log in runs:
        if r.get("kind") == "repeat":
            groups[(r.get("label", ""), r.get("system"), r.get("tree"))].append((r, log))
    # 落ちた回は、わけを問わない(テストが始まる前に落ちた回も)
    is_red = lambda r, log: r.get("conclusion") != "success" or "fail" in log.tests.values()  # noqa: E731
    red = sum(is_red(*x) for g in groups.values() for x in g)
    total = sum(map(len, groups.values()))
    rep_why = "渡されていない" if not groups else (
        "読めないログがある" if any(log.why for g in groups.values() for _, log in g) else None
    )

    sums = sum(files.values(), Counter())
    judged = sums["caught"] + sums["missed"] + sums["timeout"]
    left = sums["made"] - judged - sums["unviable"]

    slow_tests, slow_suites = defaultdict(list), defaultdict(list)
    for r, log in runs:
        for name, s in log.seconds.items():
            slow_tests[name].append(s)
        for name, s in log.suites.items():
            slow_suites[(name, r.get("system"), r.get("label") or r.get("kind"))].append(s)
    middle = lambda v: sorted(v)[len(v) // 2]  # noqa: E731
    slow = sorted(((middle(v), max(v), k) for k, v in slow_tests.items()), reverse=True)
    suites = sorted(((middle(v), max(v), k) for k, v in slow_suites.items()), reverse=True, key=lambda x: x[0])

    esc_why = None if escapes else "渡されていない"
    found = escapes["found"] if escapes else []
    looked = escapes.get("prs_looked") if escapes else None
    numbers = {
        "flaky_tests": number(len(flaky), "件", alone, len(flaky)),
        "flaky_rate": number(rate(len(flaky), len(compared)), "割合", alone, rate(len(flaky), len(compared))),
        "compared_tests": number(len(compared), "件", why, len(compared)),
        "failed_after_change": number(len(changed), "件", why, len(changed)),
        "unread_logs": number(len(unread), "件", None if runs or docs else why),
        "docs_only_runs": number(len(docs), "回", None if runs or docs else why),
        "never_ran": number(len(never), "件", why, len(never)),
        "main_failed_rate": number(rate(len(ci_failed), len(ci_ids)), "割合", None if ci else ci_why),
        "main_red_rate": number(rate(len(ci_red), len(ci_ids)), "割合", ci_why, rate(len(ci_red), len(ci_ids))),
        "repeats": number(
            min(map(len, groups.values()), default=0), "回", rep_why, min(map(len, groups.values()), default=0)
        ),
        "repeat_red_rate": number(rate(red, total), "割合", rep_why, rate(red, total)),
        "mutants_caught_rate": number(
            rate(sums["caught"], judged), "割合", mutants_why or (None if judged else "1つも測れていない")
        ),
        "mutants_missed": number(sums["missed"], "個", mutants_why, sums["missed"]),
        "mutants_timeout": number(sums["timeout"], "個", mutants_why, sums["timeout"]),
        "mutants_left": number(left, "個", mutants_why),
        "escapes": number(len(found), "件", esc_why),
        "escapes_rate": number(rate(len(found), looked), "割合", esc_why or (None if looked else "見た PR の数が無い")),
        "slowest_test_s": number(
            slow[0][0] if slow else None, "秒", why or (None if slow else "テストごとの秒が無い"), slow[0][0] if slow else None
        ),
        "slowest_suite_s": number(
            suites[0][0] if suites else None, "秒", why or (None if suites else "組ごとの秒が無い"), suites[0][0] if suites else None
        ),
    }
    return {
        "numbers": numbers,
        "flaky": [
            {"test": k, **v, "where": panics_of(runs, k)} for k, v in sorted(flaky.items(), key=lambda x: -x[1]["fail"])
        ],
        "failed_after_change": [
            {"test": k, **v, "where": panics_of(runs, k)}
            for k, v in sorted(changed.items(), key=lambda x: -x[1]["fail"])
        ],
        "failures": failures(runs),
        "never_ran": sorted(never),
        "unread": unread,
        "repeats": [
            {"label": k[0], "system": k[1], "tree": k[2], "runs": len(g), "red": sum(is_red(*x) for x in g)}
            for k, g in sorted(groups.items(), key=str)
        ],
        "mutants": {"files": {k: dict(v) for k, v in files.items()}, "total": dict(sums), "missed": missed},
        "escapes": {"by_why": dict(Counter(e.get("why") or UNKNOWN for e in found).most_common()), "found": found},
        "slow_tests": [{"test": k, "s": s, "max_s": top} for s, top, k in slow],
        "slow_suites": [{"suite": k[0], "system": k[1], "label": k[2], "s": s, "max_s": top} for s, top, k in suites],
    }


# --- 線 ---


def judge(numbers, lines):
    """線ごとに、満たすか。1つでも分からなければ、全体は満たさない"""
    each = {}
    for name, line in lines.items():
        n = numbers.get(name)
        value = n["value"] if n else None
        if value is None or not line.keys() or line.keys() - {"min", "max"}:
            # 名前や書き方の間違った線も、満たしたことにしない
            how = UNKNOWN
        elif value < line.get("min", value) or value > line.get("max", value):
            how = NOT_MET
        else:
            how = MET
        each[name] = {"value": value, "line": line, "verdict": how}
    ok = bool(each) and all(e["verdict"] == MET for e in each.values())
    return {"all": MET if ok else NOT_MET, "each": each}


# --- 表 ---


def show(n):
    if n["value"] is None:
        return f"{UNKNOWN}({n['why']}{f'。見えた分だけなら {n['seen']}' if n.get('seen') is not None else ''})"
    return f"{n['value'] * 100:.1f}%" if n["unit"] == "割合" else f"{n['value']:g}{n['unit']}"


TITLES = {
    "flaky_tests": "揺れたテスト",
    "flaky_rate": "揺れたテストの割合(同じ中身で2回以上流したもののうち)",
    "compared_tests": "同じ中身で2回以上流し、比べられたテスト",
    "failed_after_change": "落ちたが、同じ中身で通ったことは無いテスト(揺れとは言えない)",
    "unread_logs": "読めないログ",
    "docs_only_runs": "説明書だけでテストを省いた PR の CI",
    "never_ran": "いつも飛ばされ、1度も流れていないテスト",
    "main_failed_rate": "main の CI が落ちた割合(わけを問わない。アプリのジョブも)",
    "main_red_rate": "main の CI が、Rust のテストで落ちた割合",
    "repeats": "同じ中身でくり返した回数(少ないほうの組)",
    "repeat_red_rate": "くり返しのうち、落ちた回の割合",
    "mutants_caught_rate": "わざと入れた間違いに気付いた割合(終わらなくなったものは、気付いたに入れない)",
    "mutants_missed": "気付かなかった間違い",
    "mutants_timeout": "終わらなくなった間違い",
    "mutants_left": "まだ測っていない間違い",
    "escapes": "main に入ったあとで見つかった不具合",
    "escapes_rate": "同じ、見た PR の数に対する割合",
    "slowest_test_s": "いちばん遅いテスト(真ん中の値)",
    "slowest_suite_s": "いちばん遅いテストの組(真ん中の値)",
}


def table(head, rows):
    cell = lambda x: str(x).replace("|", "\\|").replace("\n", " ")  # noqa: E731
    if not rows:
        return "(無し)\n"
    return "\n".join(
        ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
        + ["| " + " | ".join(map(cell, r)) + " |" for r in rows]
    ) + "\n"


def markdown(r, top):
    where = lambda t: "<br>".join(f"`{w['at']}` {w['said'][:100]}(×{w['times']})" for w in t["where"])  # noqa: E731
    out = ["## 数", table(["数", "いま"], [(TITLES[k], show(n)) for k, n in r["numbers"].items()])]
    out += [
        "## 揺れたテスト",
        table(["テスト", "落ちた / 流した", "落ちた所"], [(t["test"], f"{t['fail']} / {t['runs']}", where(t)) for t in r["flaky"]]),
        "## 落ちたが、同じ中身で通ったことは無いテスト",
        table(["テスト", "落ちた", "落ちた所"], [(t["test"], t["fail"], where(t)) for t in r["failed_after_change"]]),
        "## 落ちたジョブの種類",
        table(
            ["種類", *r["failures"]],
            [("流したジョブ", *(c.get("jobs", 0) for c in r["failures"].values()))]
            + [(title, *(c.get(k, 0) for c in r["failures"].values())) for k, title in FAILURES.items()],
        ),
        "## くり返し",
        table(
            ["組", "機械", "中身", "回数", "落ちた回"],
            [(g["label"], g["system"], (g["tree"] or UNKNOWN)[:8], g["runs"], g["red"]) for g in r["repeats"]],
        ),
        "## わざと入れた間違い",
        table(
            ["ファイル", "入れられる", "気付いた", "気付かない", "終わらない", "組み立たない"],
            [
                (f, *(c.get(k, 0) for k in ("made", "caught", "missed", "timeout", "unviable")))
                for f, c in [*r["mutants"]["files"].items(), ("計", r["mutants"]["total"])]
                if c
            ],
        ),
        "## main に入ったあとで見つかった不具合",
        table(["なぜ見つからなかったか", "件数"], r["escapes"]["by_why"].items()),
        f"## 遅いテスト(上から {top} 件)",
        table(["テスト", "真ん中", "最大"], [(t["test"], f"{t['s']:.1f}秒", f"{t['max_s']:.1f}秒") for t in r["slow_tests"][:top]]),
        "## 遅いテストの組",
        table(
            ["組", "どこで", "真ん中", "最大"],
            [
                (t["suite"], f"{t['system']} {t['label'] or ''}", f"{t['s']:.0f}秒", f"{t['max_s']:.0f}秒")
                for t in r["slow_suites"][:top]
            ],
        ),
    ]
    if r["unread"]:
        out += ["## 読めないログ", table(["どれ", "わけ"], [(u["id"], u["why"]) for u in r["unread"]])]
    if v := r.get("verdict"):
        limit = lambda e: "・".join(f"{'以上' if k == 'min' else '以下'} {x}" for k, x in e["line"].items())  # noqa: E731
        out += [
            f"## 線:{v['all']}",
            table(
                ["数", "線", "いま", ""],
                [
                    (TITLES.get(k, k), limit(e), e["value"] if e["value"] is not None else UNKNOWN, e["verdict"])
                    for k, e in v["each"].items()
                ],
            ),
        ]
    return "\n".join(out)


# --- 集める ---


def gh(path, *more):
    return subprocess.run(["gh", "api", *more, path], check=True, capture_output=True).stdout.decode(errors="replace")


def give_up_at_the_limit(e):
    """上限に達したのなら、1つずつ「取れなかった」にせず、全部をやめる"""
    if b"rate limit" in (e.stderr or b""):
        raise SystemExit("GitHub の API の上限に達した。上限が戻ってから、同じフォルダで流し直す(取れた分は、取り直さない)") from e


class Kept:
    """前に取ったもの(フォルダの中の JSON)。終わる前に止まっても、取れた分は残す"""

    def __init__(self, path):
        self.path = path
        self.all = json.loads(path.read_text()) if path.exists() else {}

    def get(self, key, take):
        if key not in self.all:
            self.all[key] = take()
        return self.all[key]

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.path.write_text(json.dumps(self.all, ensure_ascii=False))


def gh_log(path):
    """CI のログには色の印が入っている。新しい gh は、そのまま出してよいと言わないと断り、古い gh は、その指定を知らない"""
    try:
        return gh(path, "--allow-escape-sequences")
    except subprocess.CalledProcessError as e:
        if b"unknown flag" not in e.stderr:
            raise
        return gh(path)


def pages(path, key):
    n = 1
    while True:
        try:
            got = json.loads(gh(f"{path}{'&' if '?' in path else '?'}per_page=100&page={n}"))[key]
        except subprocess.CalledProcessError as e:
            give_up_at_the_limit(e)
            raise
        yield from got
        if len(got) < 100:
            return
        n += 1


TESTED = re.compile(r"git log -1 --format=%H\s*\n\S+ ([0-9a-f]{40})")
SYSTEM = re.compile(r"^nix\((.+)\)$")
APPS = re.compile(r"^(?:apps\(mac|apple$)")  # apple は、2026-12-31 までの名前
# 上限の時間を超えたジョブも、GitHub は「止められた」と言う。PR では、次の push で止められたものと見分けられないので、
# ci.yml の上限(短いほうで 40 分)より長く動いていたら、時間切れかもしれないとみなす
LIMIT_MINUTES = 40
MOST = 1000  # GitHub は、絞り込んだ一覧を、ここまでしか返さない


def fetch(folder, repo, workflow, last):
    """main の直近の回と、そのあいだの PR の回(同じ中身を何度か流しているので、揺れが分かる)のログを取る"""
    (folder / "logs").mkdir(parents=True, exist_ok=True)
    base = f"repos/{repo}/actions/workflows/{workflow}/runs"
    # 途中で止めた回の中にも、落ち終えたジョブがある。やり直している最中の回にも、前の失敗がある。1度目が動いている回だけを外す
    ended = lambda r: r["conclusion"] or r.get("run_attempt", 1) > 1  # noqa: E731
    picked, since = [], None
    for r in pages(f"{base}?branch=main&event=push", "workflow_runs"):
        if ended(r):
            picked.append(("main", r))
            since = r["created_at"]
        if len(picked) == last:
            break
    looked, missing = 0, []
    for r in pages(f"{base}?event=pull_request", "workflow_runs"):
        looked += 1
        if since is None or r["created_at"] < since:
            break
        if ended(r):
            picked.append(("pr", r))
    else:
        if looked >= MOST:
            print("PR の回が多すぎて、期間の頭まで届かなかった。--last を小さくする", file=sys.stderr)
            missing = [{"id": "PR の回の一覧", "kind": "pr", "why": "期間の頭まで届かなかった"}]

    def lasted(j):
        ends = [datetime.fromisoformat(j[k]) for k in ("started_at", "completed_at") if j.get(k)]
        return (ends[1] - ends[0]).total_seconds() / 60 if len(ends) == 2 else 0

    def stopped(kind, j):
        """PR で、次の push などで止められたジョブ。落ちたテストがログに見えていれば、その失敗だけは使う"""
        return j["conclusion"] == "cancelled" and kind == "pr" and lasted(j) < LIMIT_MINUTES

    def unsure(kind, j):
        """結果の分からないジョブなら、そのわけ。数えなくてよいものは None"""
        if j["conclusion"] in ("success", "failure", "skipped", "neutral", None):
            known = SYSTEM.match(j["name"]) or APPS.match(j["name"])
            return f"知らないジョブ {j['name']} が落ちた" if j["conclusion"] == "failure" and not known else None
        if stopped(kind, j):
            return None
        return f"{j['name']} が、終わる前に止まった({j['conclusion']})"

    def jobs(item):
        kind, r = item
        # やり直して通ったジョブの、前の失敗も取る(filter=all)
        keep = ("id", "name", "conclusion", "started_at", "completed_at", "runner_name")
        take = lambda: [  # noqa: E731
            {k: j.get(k) for k in keep} for j in pages(f"repos/{repo}/actions/runs/{r['id']}/jobs?filter=all", "jobs")
        ]
        # やり直せば updated_at が変わるので、取り直す
        listed = known_jobs.get(f"{r['id']} {r.get('updated_at')}", take) if r["conclusion"] else take()
        done = lambda j: j["conclusion"] in ("success", "failure") and (SYSTEM.match(j["name"]) or APPS.match(j["name"]))  # noqa: E731
        # 動かす機械(runner)が決まる前に止められたものは、始まっていないので、ログも無い
        read = lambda j: SYSTEM.match(j["name"]) and stopped(kind, j) and j.get("runner_name")  # noqa: E731
        return [(kind, r, j) for j in listed if done(j) or unsure(kind, j) or read(j)]

    def take(item):
        kind, r, j = item
        run = {"id": f"{r['id']}/{j['id']}", "kind": kind, "conclusion": j["conclusion"], "at": r["created_at"]}
        if why := unsure(kind, j):
            return run | {"system": j["name"], "why": why}
        if APPS.match(j["name"]):
            return run | {"system": "apps", "only_result": True}
        path = f"logs/{j['id']}.log"
        try:
            old = folder / path
            text = old.read_text() if old.exists() else gh_log(f"repos/{repo}/actions/jobs/{j['id']}/logs")
        except subprocess.CalledProcessError as e:
            give_up_at_the_limit(e)
            print(f"ログを取れない({j['id']}): {e.stderr.decode(errors='replace').strip()[:200]}", file=sys.stderr)
            text = ""
        if text and not old.exists():
            part = old.with_suffix(f".{r['id']}.part")
            part.write_text(text)
            part.replace(old)
        # ログを取れなかったのなら、失敗があったか分からないので残す(空のログは、読めないログになる)
        if text and stopped(kind, j) and "fail" not in read_log(text, "cancelled").tests.values():
            return None
        m = TESTED.search(text)
        commit = m and m.group(1)
        return run | {"system": SYSTEM.match(j["name"]).group(1), "commit": commit, "log": path}

    def tree(commit):
        try:
            return commit, known_trees.get(commit, lambda: json.loads(gh(f"repos/{repo}/git/commits/{commit}"))["tree"]["sha"])
        except subprocess.CalledProcessError as e:
            give_up_at_the_limit(e)
            print(f"コミットの中身を聞けない({commit}): {e.stderr.decode(errors='replace').strip()[:200]}", file=sys.stderr)
            return commit, None

    with (
        Kept(folder / "jobs.json") as known_jobs,
        Kept(folder / "trees.json") as known_trees,
        ThreadPoolExecutor(12) as pool,
    ):
        all_jobs = [j for js in pool.map(jobs, picked) for j in js]
        runs = [r for r in pool.map(take, all_jobs) if r]
        trees = dict(pool.map(tree, {r["commit"] for r in runs if r.get("commit")}))
    for r in runs:
        r["tree"] = trees.get(r.get("commit"))
    save(folder, runs + missing)
    print(f"{len(picked)} 回・{len(runs)} 個のログを取った", file=sys.stderr)


def save(folder, runs):
    (folder / "runs.json").write_text(json.dumps({"runs": runs}, ensure_ascii=False, indent=1))


def repeat(folder, times, at_once, label, command):
    """同じコマンドを、くり返し流してログに残す。前の分があれば、続きに足す"""
    git = lambda *a: subprocess.run(["git", *a], check=True, capture_output=True, text=True).stdout.strip()  # noqa: E731
    if git("status", "--porcelain", "--untracked-files=no"):
        sys.exit("コミットしていない変更がある。同じ中身と言えないので、流さない")
    tree = git("rev-parse", "HEAD^{tree}")
    system = f"{os.uname().machine.replace('arm64', 'aarch64')}-{sys.platform}"  # CI(nix)と同じ呼び方
    (folder / "logs").mkdir(parents=True, exist_ok=True)
    old = folder / "runs.json"
    runs = json.loads(old.read_text())["runs"] if old.exists() else []

    def one(n):
        path = f"logs/{n}.log"
        with open(folder / path, "wb") as f:
            code = subprocess.run(command, stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL).returncode
        conclusion = "failure" if code else "success"
        print(f"{label} {n}: {conclusion}", file=sys.stderr, flush=True)
        run = {"id": f"{label or 'repeat'}-{n}", "kind": "repeat", "label": label, "system": system, "tree": tree}
        return run | {"conclusion": conclusion, "log": path}

    first = 1 + len(runs)
    with ThreadPoolExecutor(at_once) as pool:
        for r in pool.map(one, range(first, first + times)):
            runs.append(r)
            save(folder, runs)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="do", required=True)
    f = sub.add_parser("fetch")
    f.add_argument("folder", type=Path)
    f.add_argument("--repo", default="shiroinock/garenne")
    f.add_argument("--workflow", default="ci.yml")
    f.add_argument("--last", type=int, default=100)
    f = sub.add_parser("repeat")
    f.add_argument("folder", type=Path)
    f.add_argument("--times", type=int, default=20)
    f.add_argument("--at-once", type=int, default=1)
    f.add_argument("--label", default="")
    f.add_argument("command", nargs="+")
    f = sub.add_parser("report")
    f.add_argument("--runs", type=Path, action="append", default=[])
    f.add_argument("--mutants", type=Path, action="append", default=[])
    f.add_argument("--escapes", type=Path)
    f.add_argument("--lines", type=Path)
    f.add_argument("--json", type=Path)
    f.add_argument("--top", type=int, default=15)
    a = p.parse_args()
    if a.do == "fetch":
        return fetch(a.folder, a.repo, a.workflow, a.last)
    if a.do == "repeat":
        return repeat(a.folder, a.times, a.at_once, a.label, a.command)
    escapes = json.loads(a.escapes.read_text()) if a.escapes else None
    r = measure(load_runs(a.runs), load_mutants(a.mutants), escapes)
    if a.lines:
        r["verdict"] = judge(r["numbers"], tomllib.loads(a.lines.read_text()))
    if a.json:
        a.json.write_text(json.dumps(r, ensure_ascii=False, indent=1) + "\n")
    print(markdown(r, a.top))


if __name__ == "__main__":
    main()
