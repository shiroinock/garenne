#!/usr/bin/env python3
"""`scripts/test-trust.py` の判定を確かめる。`nix flake check` の中で流れる(flake.nix の checks.test-trust)"""

import importlib.util
import json
import pathlib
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
            how = "failure" if "FAILED" in text else "success"
            out.append(
                {"id": f"{i}/1", "kind": "main", "system": "x86_64-linux", "tree": tree, "conclusion": how, "log": f"{i}.log"}
            )
        (d / "runs.json").write_text(json.dumps({"runs": out}))
        return trust.load_runs([d])


def measured(*logs):
    return trust.measure(runs(*logs), NONE, None)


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
        cut = whole[: whole.index("test b")] + "2026-12-30T18:11:25Z garenne> error: could not compile `garenne` (lib)\n"
        self.assertIsNone(trust.read_log(cut, "failure").why)
        # 通った回や、わけの無い切れ方(時間切れなど)は、読めたことにしない
        self.assertIsNotNone(trust.read_log(cut, "success").why)
        self.assertIsNotNone(trust.read_log(whole[: whole.index("test b")], "failure").why)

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
    names = [n for n, f in vars(Trust).items() if callable(f) and not n.startswith("_")]
    return unittest.TestSuite(map(Trust, names))


if __name__ == "__main__":
    unittest.main(verbosity=2)
