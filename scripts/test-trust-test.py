#!/usr/bin/env python3
"""`scripts/test-trust.py` の判定を確かめる。`nix flake check` の中で流れる(flake.nix の checks.test-trust)"""

import contextlib
import importlib.util
import io
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("test_trust", HERE / "test-trust.py")
trust = importlib.util.module_from_spec(spec)
sys.dont_write_bytecode = True
spec.loader.exec_module(trust)

NONE = ({}, [], "渡されていない")


def ci_log(**tests):
    """GitHub の macOS のログと同じ形(時刻と、パッケージの名前と、ESC の落ちた色の印が付く)"""
    say = {"ok": "ok", "FAILED": "FAILED", "ignored": "ignored"}
    n = {k: sum(v == k for v in tests.values()) for k in say}
    lines = [
        "     Running tests/core/main.rs (target/ci/deps/core-d61fb138e921e651)",
        f"running {len(tests)} tests",
        *(f"test {name} ... {how}(B" for name, how in tests.items()),
        f"test result: {'FAILED' if n['FAILED'] else 'ok'}(B. {n['ok']} passed; {n['FAILED']} failed; "
        f"{n['ignored']} ignored; 0 measured; 0 filtered out; finished in 1.25s",
    ]
    return "".join(f"2026-12-30T18:11:24.5592330Z garenne> {x}\n" for x in lines)


def runs(*logs):
    """(tree, ログ) の並びを、fetch が作るのと同じフォルダにして読み戻す"""
    with tempfile.TemporaryDirectory() as d:
        d = pathlib.Path(d)
        out = []
        for i, (tree, text) in enumerate(logs):
            (d / f"{i}.log").write_text(text)
            how = "failure" if "FAILED" in text or "error:" in text else "success"
            out.append(
                {"id": f"{i}/1", "kind": "main", "system": "x86_64-linux", "tree": tree, "conclusion": how, "log": f"{i}.log"}
            )
        (d / "runs.json").write_text(json.dumps({"runs": out}))
        return trust.load_runs([d])


def measured(*logs):
    return trust.measure(runs(*logs), NONE, None)


FIRST, OLD = "2026-12-01T00:00:00Z", "2026-11-01T00:00:00Z"


def ran(i, how, at="2026-12-30T00:00:00Z"):
    return {"id": i, "conclusion": how, "created_at": at}


def job(i, how, name="nix(x86_64-linux)", minutes=10):
    times = {"started_at": "2026-12-30T00:00:00Z", "completed_at": f"2026-12-30T{minutes // 60:02}:{minutes % 60:02}:00Z"}
    return {"id": i, "conclusion": how, "name": name, "runner_name": "r", **times}


class Trust(unittest.TestCase):
    def a_test_that_fails_and_passes_on_the_same_code_is_flaky(self):
        r = measured(("t1", ci_log(a="ok", b="FAILED")), ("t1", ci_log(a="ok", b="ok")))
        self.assertEqual([(t["test"], t["fail"], t["runs"]) for t in r["flaky"]], [("core(tests/core/main.rs)::b", 1, 2)])
        self.assertEqual(r["numbers"]["flaky_tests"]["value"], 1)
        self.assertEqual(r["numbers"]["flaky_rate"]["value"], 0.5)
        self.assertEqual(r["failed_after_change"], [])

    def a_failure_after_a_code_change_is_not_called_flaky(self):
        r = measured(("t1", ci_log(a="ok")), ("t1", ci_log(a="ok")), ("t2", ci_log(a="FAILED")))
        self.assertEqual(r["flaky"], [])
        self.assertEqual(r["numbers"]["flaky_tests"]["value"], 0)
        self.assertEqual([t["test"] for t in r["failed_after_change"]], ["core(tests/core/main.rs)::a"])

    def a_failed_job_is_told_by_what_the_log_shows(self):
        broken = "garenne> error: could not compile `garenne` (lib) due to 1 previous error\n"
        done = "garenne>     Finished `release` profile [optimized] target(s) in 4m 33s\n"
        # 並んで動く別のパッケージが済んでいても、garenne のリリース用は済んでいない
        other = done.replace("garenne>", "garenne-pty>")
        for text, want in [
            (ci_log(a="FAILED"), "test"),
            (done + broken, "test_build"),
            (broken, "release_build"),
            (other + broken, "release_build"),
            # PR の CI は、テスト用のビルドしかしない
            (broken.replace("garenne>", "garenne-tested>"), "test_build"),
            ("error: unable to download 'https://cache.nixos.org/x.narinfo': Timeout was reached\n", "outside"),
            ("error: Cannot build '/nix/store/x-garenne-spec.drv'.\n", "other"),
        ]:
            with self.subTest(want):
                self.assertEqual(trust.read_log(text, "failure").failed_as, want)
        self.assertIsNone(trust.read_log(ci_log(a="ok"), "success").failed_as)

    def an_unreadable_log_is_unknown_not_a_pass(self):
        whole = ci_log(a="ok", b="ok")
        cut = whole[: whole.index("test b")]
        for broken in ["", "何かの文\n", cut, whole.replace("2 passed", "3 passed")]:
            with self.subTest(broken=broken):
                # 読めた2回だけなら、揺れは 0 件と言える形にしておく
                seen = ("t1", ci_log(a="FAILED", b="ok"))
                self.assertEqual(measured(seen, seen)["numbers"]["flaky_tests"]["value"], 0)
                r = measured(seen, seen, ("t1", broken))
                # 切れたログの「a は通った」を使うと、揺れたことになってしまう
                self.assertEqual(r["flaky"], [])
                n = r["numbers"]
                self.assertEqual(n["unread_logs"]["value"], 1)
                self.assertIsNone(n["flaky_tests"]["value"])
                self.assertIsNone(n["main_red_rate"]["value"])
                self.assertEqual(trust.judge(n, {"main_red_rate": {"max": 1}})["all"], trust.NOT_MET)

    def a_log_cut_because_the_other_package_did_not_build_is_read(self):
        whole = ci_log(a="ok", b="ok")
        cut = "".join(whole.splitlines(True)[:3]) + "2026-12-30T18:11:25Z garenne-pty> error: could not compile `garenne-pty` (lib)\n"
        self.assertIsNone(trust.read_log(cut, "failure").why)
        # 通った回や、わけの無い切れ方(時間切れなど)は、読めたことにしない
        self.assertIsNotNone(trust.read_log(cut, "success").why)
        self.assertIsNotNone(trust.read_log(whole[: whole.index("test b")], "failure").why)

    def a_failure_whose_reason_is_not_in_the_log_is_unknown(self):
        whole = ci_log(a="FAILED", b="FAILED", c="ok")
        for name, text in [
            ("始まったところで切れた", "running 3 tests\n"),
            ("わけが無い", "##[error]Process completed with exit code 1.\n"),
            ("落ちたテストの行が1つ足りない", "".join(x for x in whole.splitlines(True) if "test b" not in x)),
            ("落ちたテストのあるパッケージが、途中で切れた", whole[: whole.index("test c")]),
        ]:
            with self.subTest(name):
                self.assertIsNotNone(trust.read_log(text, "failure").why)
        self.assertIsNone(trust.read_log(whole, "failure").why)
        # 別の検査が落ちて止められたのなら、切れていて正しい
        stopped = whole[: whole.index("test a")] + "error: Cannot build '/nix/store/abc-garenne-spec.drv'.\n"
        self.assertIsNone(trust.read_log(stopped, "failure").why)
        own = stopped.replace("garenne-spec", "garenne-0.1.0")
        # 自分が落ちて切れたのなら、読めていない。待っていたものが作れなかったことや、取り直して済んだ通信の失敗は、わけにならない
        waited = "error: Cannot build '/nix/store/abc-garenne-portable.drv'.\n       Reason: 1 dependency failed.\n"
        retried = "warning: error: unable to download 'https://x': HTTP error 502; retrying in 300 ms\n"
        resumed = retried.replace("retrying in", "retrying from offset 1048576 in")
        for text in [own, own + waited, retried + own, retried, resumed]:
            self.assertIsNotNone(trust.read_log(text, "failure").why, text)
        other = trust.read_log(retried + "error: Cannot build '/nix/store/abc-garenne-spec.drv'.\n", "failure")
        self.assertEqual((other.failed_as, other.why), ("other", None))

    def a_failure_seen_in_an_unreadable_log_is_still_listed(self):
        whole = ci_log(a="ok", b="FAILED", c="ok")
        r = measured(("t1", ci_log(a="ok", b="ok", c="ok")), ("t1", whole[: whole.index("test c")]))
        self.assertEqual([t["test"] for t in r["flaky"]], ["core(tests/core/main.rs)::b"])
        self.assertEqual((r["numbers"]["flaky_tests"]["value"], r["numbers"]["flaky_tests"]["seen"]), (None, 1))

    def a_run_of_unknown_code_makes_the_count_unknown(self):
        good = ("t1", ci_log(a="ok"))
        self.assertEqual(measured(good, good)["numbers"]["flaky_tests"]["value"], 0)
        self.assertIsNone(measured(good, good, (None, ci_log(a="FAILED")))["numbers"]["flaky_tests"]["value"])

    def a_retry_in_one_log_does_not_hide_the_first_failure(self):
        for text in [ci_log(b="FAILED") + ci_log(b="ok"), ci_log(b="ok") + ci_log(b="FAILED")]:
            log = trust.read_log(text, "success")
            self.assertEqual(log.tests, {"core(tests/core/main.rs)::b": "fail"})
            self.assertIsNotNone(log.why)

    def only_the_same_kind_of_machine_is_compared(self):
        both = runs(("t1", ci_log(a="ok")), ("t1", ci_log(a="FAILED")))
        self.assertEqual(len(trust.measure(both, NONE, None)["flaky"]), 1)
        both[1][0]["system"] = "aarch64-darwin"
        self.assertEqual(trust.measure(both, NONE, None)["flaky"], [])

    def repeats_are_counted_by_the_smallest_group_of_the_same_code(self):
        def repeated(*logs):
            out = runs(*logs)
            for r, _ in out:
                r["kind"] = "repeat"
            return trust.measure(out, NONE, None)["numbers"]

        good, bad = ("t1", ci_log(a="ok")), ("t1", ci_log(a="FAILED"))
        n = repeated(good, good, good, bad)
        self.assertEqual((n["repeats"]["value"], n["repeat_red_rate"]["value"]), (4, 0.25))
        self.assertEqual(repeated(good, good, good, ("t2", good[1]))["repeats"]["value"], 1)
        # 1つでも読めなければ、回数も時間も言わない
        n = repeated(good, good, ("t1", ""))
        self.assertEqual([n[k]["value"] for k in ("repeats", "repeat_red_rate", "slowest_suite_s")], [None] * 3)
        # テストが始まる前に落ちた回も、落ちた回
        out = runs(good, ("t1", "error: could not compile `garenne` (lib)\n"))
        for r, _ in out:
            r["kind"] = "repeat"
        self.assertEqual(trust.measure(out, NONE, None)["numbers"]["repeat_red_rate"]["value"], 0.5)

    def fetched(self, main, pr, listed, log=None):
        """偽の GitHub から2度取って、数える。期間の重なる2つを渡しても、2度は数えない"""
        text = "git log -1 --format=%H\n2026-12-30T00:00:00Z " + "a" * 40 + "\n"

        def gh(path, *_):
            if "/runs?" in path:
                page = int(path.rsplit("page=", 1)[1])
                rows = main if "event=push" in path else pr
                return json.dumps({"workflow_runs": rows[100 * page - 100 : 100 * page]})
            if "/jobs?" in path:
                self.assertIn("filter=all", path)
                return json.dumps({"jobs": listed.get(int(path.split("/runs/")[1].split("/")[0]), [])})
            if path.endswith("/logs"):
                return text + (log or (lambda _: ci_log(a="ok")))(path)
            return json.dumps({"tree": {"sha": "t1"}})

        old, trust.gh = trust.gh, gh
        try:
            with tempfile.TemporaryDirectory() as d, contextlib.redirect_stderr(io.StringIO()):
                both = [pathlib.Path(d) / "1", pathlib.Path(d) / "2"]
                for folder in both:
                    trust.fetch(folder, "o/r", "ci.yml", 100)
                return trust.measure(trust.load_runs(both), NONE, None)
        finally:
            trust.gh = old

    def docs_only_runs_are_counted_once_and_do_not_hide_failures(self):
        marker = "2026-12-30T18:11:24.5592330Z garenne-ci-scope: docs\n"
        listed = {
            2: [job(21, "success"), job(22, "success", "nix(aarch64-linux)"), job(23, "success", "nix(aarch64-darwin)")]
        }
        main = [ran(1, "success", FIRST)]
        pr = [ran(2, "success")]
        report = self.fetched(main, pr, listed, lambda _: marker)
        self.assertEqual(report["numbers"]["docs_only_runs"]["value"], 1)
        self.assertEqual(report["numbers"]["unread_logs"]["value"], 0)
        self.assertEqual(report["failures"], {})
        self.assertIsNone(report["numbers"]["compared_tests"]["value"])

        self.assertTrue(trust.read_log(marker, "success").why)
        self.assertTrue(trust.read_log("echo " + marker, "success", pr=True).why)
        self.assertTrue(trust.read_log(marker, "failure", pr=True).why)
        self.assertTrue(trust.read_log(marker + "running 2 tests", "success", pr=True).why)
        log = trust.read_log(marker + ci_log(a="FAILED"), "success", pr=True)
        self.assertFalse(log.docs_only)
        self.assertTrue(log.why)
        listed[3] = [job(31, "failure")]
        listed[4] = [job(41, "success")]
        logs = {"31": ci_log(a="FAILED"), "41": ""}
        report = self.fetched(
            main, pr + [ran(3, "failure"), ran(4, "success")], listed, lambda path: logs.get(path.split("/")[-2], marker)
        )
        self.assertEqual(report["numbers"]["docs_only_runs"]["value"], 1)
        self.assertEqual(report["numbers"]["unread_logs"]["value"], 1)
        self.assertEqual(report["failures"], {"pr": {"jobs": 2, "test": 1}})

    def fetch_takes_every_finished_job(self):
        """やり直す前の失敗・止めた回の中の失敗・アプリのジョブ・2ページ目を取り落とさない"""
        again = ran(5, None) | {"run_attempt": 2}
        pr = [*(ran(100 + n, "success") for n in range(100)), ran(2, "cancelled"), ran(3, None), again, ran(4, "success", OLD)]
        listed = {
            1: [job(11, "success"), job(12, "failure", "apps(mac, iphone)")],
            2: [job(21, "failure"), job(22, "cancelled", "nix(aarch64-linux)", 39), job(23, "cancelled", minutes=5)],
            3: [job(31, "failure"), job(32, None)],
            5: [job(51, "failure"), job(52, None)],
        }
        # 止められたジョブは、落ちたテストが見えていれば、切れていても使う
        cut = ci_log(b="FAILED", c="ok")
        logs = {"21": ci_log(a="FAILED"), "51": ci_log(a="FAILED"), "23": cut[: cut.index("test c")]}
        r = self.fetched([ran(1, "failure", FIRST)], pr, listed, lambda p: logs.get(p.split("/")[-2], ci_log(a="ok", b="ok")))
        self.assertEqual(r["failures"], {"main": {"jobs": 2, "apps": 1}, "pr": {"jobs": 3, "test": 3}})
        n = r["numbers"]
        self.assertEqual((n["main_failed_rate"]["value"], n["main_red_rate"]["value"]), (1, 0))
        self.assertEqual((n["flaky_tests"]["value"], n["unread_logs"]["value"]), (2, 0))

    def fetch_asks_only_for_what_is_new_and_stops_at_the_limit(self):
        asked, limit = [], [None]

        def gh(path, *_):
            asked.append(path)
            if limit[0] and limit[0] in path:
                raise subprocess.CalledProcessError(1, "gh", stderr=b"gh: API rate limit exceeded for user ID 1.")
            if "/runs?" in path:
                return json.dumps({"workflow_runs": rows if "event=push" in path else []})
            if "/jobs?" in path:
                return json.dumps({"jobs": [job(int(path.split("/runs/")[1].split("/")[0]) * 10, "success")]})
            if path.endswith("/logs"):
                return "git log -1 --format=%H\n2026-12-30T00:00:00Z " + path.split("/")[-2].zfill(40) + "\n" + ci_log(a="ok")
            return json.dumps({"tree": {"sha": "t1"}})

        rows = [ran(1, "success", FIRST) | {"updated_at": "1"}]
        old, trust.gh = trust.gh, gh
        try:
            with tempfile.TemporaryDirectory() as d, contextlib.redirect_stderr(io.StringIO()):
                d = pathlib.Path(d)
                again = lambda: (asked.clear(), trust.fetch(d, "o/r", "ci.yml", 100))  # noqa: E731
                for where in ["/runs?", "/jobs?", "/logs", "/git/commits/"]:
                    limit[0] = where
                    with self.assertRaises(SystemExit):
                        again()
                    self.assertFalse((d / "runs.json").exists(), where)
                limit[0] = None
                again()
                self.assertEqual([p for p in asked if "/runs?" not in p], [f"repos/o/r/git/commits/{'10'.zfill(40)}"])
                again()
                self.assertEqual([p for p in asked if "/runs?" not in p], [])
                # やり直された回と、新しい回だけを聞く
                rows[:] = [ran(2, "success", FIRST) | {"updated_at": "1"}, rows[0] | {"updated_at": "2"}]
                again()
                self.assertEqual(sum("/jobs?" in p for p in asked), 2)
                self.assertEqual(sum(p.endswith("/logs") for p in asked), 1)
                self.assertEqual(len(trust.load_runs([d])), 2)
                # やり直している最中の回は、まだ増えるので、毎回聞く
                rows[0] |= {"conclusion": None, "run_attempt": 2}
                again()
                again()
                self.assertEqual(sum("/jobs?" in p for p in asked), 1)
        finally:
            trust.gh = old

    def what_fetch_cannot_see_is_unknown(self):
        def lost(_):
            raise subprocess.CalledProcessError(1, "gh", stderr=b"HTTP 410")

        lost_of = lambda i: lambda path: lost(path) if f"/{i}/" in path else ci_log(a="ok")  # noqa: E731
        main, good, stop = [ran(1, "success", FIRST)], job(11, "success"), job(21, "cancelled", minutes=5)
        # 動かす機械が決まる前に止められたジョブには、ログが無くてよい
        n = self.fetched(main, [ran(2, "cancelled")], {1: [good], 2: [stop | {"runner_name": ""}]}, lost_of(21))["numbers"]
        self.assertEqual((n["unread_logs"]["value"], n["main_failed_rate"]["value"]), (0, 0))
        many = [ran(100 + n, "success") for n in range(trust.MOST)]
        for name, args in [
            ("main で止められた(時間切れかもしれない)", (main, [], {1: [good, job(12, "cancelled", minutes=5)]})),
            ("PR で、上限より長く動いて止められた", (main, [ran(2, "cancelled")], {1: [good], 2: [job(21, "cancelled", minutes=60)]})),
            ("知らない名前のジョブが落ちた", (main, [], {1: [good, job(12, "failure", "new")]})),
            ("ログを取れない", (main, [], {1: [good]}, lost)),
            ("止められた PR のジョブのログを取れない", (main, [ran(2, "cancelled")], {1: [good], 2: [stop]}, lost_of(21))),
            ("一覧が、期間の頭まで届かない", (main, many, {1: [good]})),
        ]:
            with self.subTest(name):
                n = self.fetched(*args)["numbers"]
                self.assertEqual((n["unread_logs"]["value"], n["flaky_tests"]["value"]), (1, None))

    def the_line_is_not_met_when_a_number_is_unknown(self):
        n = {"flaky_tests": trust.number(0), "escapes": trust.number(0, why="渡されていない")}
        line = {"max": 0}
        v = trust.judge(n, {"flaky_tests": line, "escapes": line})
        self.assertEqual({k: e["verdict"] for k, e in v["each"].items()}, {"flaky_tests": trust.MET, "escapes": trust.UNKNOWN})
        self.assertEqual(v["all"], trust.NOT_MET)
        # 名前や書き方を間違えた線・線が1つも無いときも、満たしたことにしない
        for lines in [{"flaky_test": line}, {"flaky_tests": {"maximum": 0}}, {"flaky_tests": {}}, {}]:
            self.assertEqual(trust.judge(n, lines)["all"], trust.NOT_MET, lines)
        self.assertEqual(trust.judge(n, {"flaky_tests": line})["all"], trust.MET)

    def the_line_is_not_met_when_one_number_is_below_it(self):
        n = {"flaky_tests": trust.number(0), "repeats": trust.number(19), "mutants_caught_rate": trust.number(0.9)}
        lines = {"flaky_tests": {"max": 0}, "repeats": {"min": 20}, "mutants_caught_rate": {"min": 0.8}}
        v = trust.judge(n, lines)
        self.assertEqual(v["each"]["repeats"]["verdict"], trust.NOT_MET)
        self.assertEqual(v["all"], trust.NOT_MET)
        n["repeats"] = trust.number(20)
        self.assertEqual(trust.judge(n, lines)["all"], trust.MET)
        n["flaky_tests"] = trust.number(1)
        self.assertEqual(trust.judge(n, lines)["all"], trust.NOT_MET)

    def a_skipped_test_is_not_counted_as_a_pass(self):
        r = measured(("t1", ci_log(a="ok", b="FAILED")), ("t1", ci_log(a="ok", b="ignored")))
        self.assertEqual(r["flaky"], [])
        self.assertEqual([t["test"] for t in r["failed_after_change"]], ["core(tests/core/main.rs)::b"])
        r = measured(("t1", ci_log(a="ok", b="ignored")), ("t1", ci_log(a="ok", b="ignored")))
        self.assertEqual(r["never_ran"], ["core(tests/core/main.rs)::b"])
        # 比べられたのは a だけ
        self.assertEqual(r["numbers"]["compared_tests"]["value"], 1)

    def mutants_are_counted_by_how_they_ended(self):
        def outcome(how, n):
            return {"scenario": {"Mutant": {"file": "a.rs", "name": f"a.rs:{n}"}}, "summary": how}

        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "mutants.json").write_text(json.dumps([{"file": "a.rs", "name": f"a.rs:{i}"} for i in range(6)]))
            done = [{"scenario": "Baseline", "summary": "Success"}]
            done += [outcome(h, i) for i, h in enumerate(["CaughtMutant", "CaughtMutant", "MissedMutant", "Timeout", "Unviable"])]
            (d / "outcomes.json").write_text(json.dumps({"outcomes": done}))
            n = trust.measure([], trust.load_mutants([d]), None)["numbers"]
            got = [n[f"mutants_{k}"]["value"] for k in ("caught_rate", "missed", "timeout", "left")]
            self.assertEqual(got, [0.5, 1, 1, 1])
            # 見逃したものを別のテストで見直して気付いたら、気付いたと数える。2度は数えない
            again = d / "again"
            again.mkdir()
            (again / "mutants.json").write_text("[]")
            (again / "outcomes.json").write_text(json.dumps({"outcomes": [outcome("CaughtMutant", 2)]}))
            for order in ([d, again], [again, d]):
                n = trust.measure([], trust.load_mutants(order), None)["numbers"]
                self.assertEqual((n["mutants_caught_rate"]["value"], n["mutants_missed"]["value"]), (0.75, 0))
            done[0]["summary"] = "Failure"
            (d / "outcomes.json").write_text(json.dumps({"outcomes": done}))
            self.assertIsNone(trust.measure([], trust.load_mutants([d]), None)["numbers"]["mutants_caught_rate"]["value"])


def load_tests(loader, _tests, _pattern):
    # 名前の頭が test でないので、自分で集める
    names = [n for n, f in vars(Trust).items() if callable(f) and not n.startswith("_") and n != "fetched"]
    return unittest.TestSuite(map(Trust, names))


if __name__ == "__main__":
    unittest.main(verbosity=2)
