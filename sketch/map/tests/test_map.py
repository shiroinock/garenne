"""小さい作りもののリポジトリで、計算と絵を確かめる。

    python3 -m unittest discover -s sketch/map/tests
"""

import copy
import os
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import draw_islands
import graph
import measure
import render
import source
import svg

ENV = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
for who in ("AUTHOR", "COMMITTER"):
    ENV[f"GIT_{who}_NAME"], ENV[f"GIT_{who}_EMAIL"] = "t", "t@example.invalid"

BASE = {
    "Cargo.toml": '[package]\nname = "my-app"\n',
    "src/lib.rs": "pub mod low;\npub mod mid;\npub mod hub;\nmod far;\n",
    "src/low.rs": "pub struct Low;\npub const LIMIT: u32 = 1;\n",
    "src/mid.rs": "use crate::low::{Low, LIMIT as MAX};\npub fn go(_: Low) -> u32 { MAX }\n#[cfg(test)]\nmod tests {\n    use crate::far::Far;\n    fn t(_: Far) {}\n}\n",
    "src/hub.rs": "mod a;\nmod b;\nuse a::*;\nuse b::*;\npub struct Core;\nfn start() { run_a(); }\n",
    "src/hub/a.rs": "use super::*;\npub(super) fn run_a() { run_b(); let s: &'static str = \"Core\"; }\nfn secret() {}\n",
    "src/hub/b.rs": "use super::*;\npub(super) fn run_b() { let _ = Core; secret(); }\n",
    "src/far.rs": "// use crate::low::Low;\npub struct Far;\n",
    "tests/it.rs": "use my_app::low::Low;\n",
    "app/Sources/Ui/Model.swift": "struct Model { enum Inner {} }\nprivate struct Hidden {}\n",
    "app/Sources/Ui/View.swift": 'struct View { let m: Model; let t = "Far \\(Model.self)"; let h: Hidden } // Model\n',
}


class Fixture:
    def __init__(self, folder):
        self.dir = folder
        self.clock = 1_700_000_000
        self.git("init", "-q", "-b", "main")

    def git(self, *args):
        env = {**ENV, "GIT_AUTHOR_DATE": f"{self.clock} +0000", "GIT_COMMITTER_DATE": f"{self.clock} +0000"}
        return subprocess.run(["git", "-C", self.dir, *args], check=True, env=env, stdout=subprocess.PIPE).stdout.decode().strip()

    def commit(self, files, message="x"):
        for path, body in files.items():
            full = os.path.join(self.dir, path)
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "w") as f:
                f.write(body)
        self.clock += 60
        self.git("add", "-A")
        self.git("commit", "-q", "-m", message)
        return self.git("rev-parse", "HEAD")


class MapTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        r = cls.repo = Fixture(cls.tmp.name)
        cls.first = r.commit(BASE)
        for i in range(3):
            r.commit({"src/low.rs": BASE["src/low.rs"] + f"// {i}\n" * 3, "app/Sources/Ui/Model.swift": BASE["app/Sources/Ui/Model.swift"] + f"// {i}\n"})
        os.rename(os.path.join(r.dir, "src/far.rs"), os.path.join(r.dir, "src/away.rs"))
        r.commit({"src/lib.rs": BASE["src/lib.rs"].replace("far", "away"), "src/mid.rs": BASE["src/mid.rs"].replace("far", "away")})
        # low が mid に頼り返して、循環になる
        cls.last = r.commit({"src/low.rs": "use crate::mid;\npub struct Low;\npub const LIMIT: u32 = 1;\nfn x() { mid::go(Low); }\n"})
        cls.old = measure.measure(r.dir, cls.first)
        cls.now = measure.measure(r.dir, "HEAD")

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def edges(self, d):
        return {(e["from"], e["to"]) for e in d["edges"]}

    def file(self, d, path):
        return next(f for f in d["files"] if f["path"] == path)

    def test_edges(self):
        self.assertEqual(
            self.edges(self.old),
            {
                ("src/mid.rs", "src/low.rs"),
                ("src/hub.rs", "src/hub/a.rs"),
                ("src/hub/a.rs", "src/hub/b.rs"),  # super::* を通して見える、隣のファイルの関数
                ("src/hub/b.rs", "src/hub.rs"),
                ("tests/it.rs", "src/low.rs"),
                ("app/Sources/Ui/View.swift", "app/Sources/Ui/Model.swift"),
            },
        )

    def test_private_and_words_are_not_edges(self):
        names = {n for e in self.old["edges"] for n in e["top"]}
        self.assertNotIn("secret", names)  # pub の無い関数は、隣から見えない
        self.assertNotIn("str", names)  # &'static str は宣言ではない
        self.assertNotIn("Hidden", names)

    def test_cycles_and_cut(self):
        self.assertEqual(self.old["cycles"], [["src/hub.rs", "src/hub/a.rs", "src/hub/b.rs"]])
        self.assertIn(["src/low.rs", "src/mid.rs"], self.now["cycles"])
        self.assertEqual(self.now["summary"]["mutual_pairs"], 1)
        self.assertEqual(self.old["cuts"][0]["left"], [])

    def test_lines_and_roles(self):
        mid = self.file(self.old, "src/mid.rs")
        self.assertEqual((mid["lines"], mid["code"], mid["inline_test_code"]), (7, 2, 5))
        self.assertEqual(self.file(self.old, "tests/it.rs")["role"], "test")
        self.assertEqual(self.file(self.old, "src/hub.rs")["module"], "src/hub")

    def test_history(self):
        self.assertEqual(self.file(self.now, "src/low.rs")["changes"]["commits"], 5)
        self.assertEqual(self.file(self.now, "src/away.rs")["changes"]["commits"], 2)  # 名前が変わる前の分も
        pair = next(p for p in self.now["pairs"] if {p["a"], p["b"]} == {"src/low.rs", "app/Sources/Ui/Model.swift"})
        self.assertEqual((pair["together"], pair["either"], pair["strength"], pair["linked"]), (4, 5, 0.8, False))

    def test_wide_commit_is_not_a_pair(self):
        d = measure.measure(self.repo.dir, self.last, wide=2)
        self.assertEqual(d["window"]["too_wide_for_pairs"], 2)
        self.assertEqual(d["pairs"][0]["together"], 3)

    def test_same_commit_same_bytes(self):
        dirty = os.path.join(self.repo.dir, "src/dirty.rs")
        with open(dirty, "w") as f:
            f.write("pub struct Dirty;\n")
        try:
            tool = os.path.abspath(measure.__file__)
            outs = {
                subprocess.run([sys.executable, tool, "--repo", self.repo.dir], check=True, stdout=subprocess.PIPE, env={**ENV, "PYTHONHASHSEED": s}).stdout
                for s in ("1", "2", "3")
            }
        finally:
            os.remove(dirty)
        self.assertEqual(outs, {measure.dump(self.now).encode()})

    def test_shallow_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "clone", "-q", "--depth", "1", f"file://{self.repo.dir}", d], check=True, env=ENV)
            with self.assertRaises(SystemExit):
                measure.measure(d)

    def test_drawings(self):
        # 絵の部品は 300 行に満たないモジュールを省くので、行数を増やして描く
        old, now = copy.deepcopy(self.old), copy.deepcopy(self.now)
        for d in (old, now):
            for f in d["files"]:
                f["code"] *= 200
            for m in d["modules"]:
                m["code"] *= 200
        for kind, draw in render.DRAW.items():
            for theme in ("light", "dark"):
                with self.subTest(kind=kind, theme=theme):
                    text = draw(old, now, theme) if kind == "compare" else draw(now, theme)
                    root = ET.fromstring(text)
                    self.assertNotIn("href", text)
                    self.assertNotIn("url(http", text)
                    small = [t for t in root.iter("{http://www.w3.org/2000/svg}text") if float(t.get("font-size")) < 13]
                    self.assertEqual(small, [])


class PartsTest(unittest.TestCase):
    def test_strip(self):
        rust = source.strip_rust('a /* x /* y */ z */ b r#"q " w"# \'"\' c // d\n\'life e')
        self.assertEqual(rust.replace("~", "").split(), ["a", "b", "c", "'life", "e"])
        swift = source.strip_swift('let a = "x \\(Foo("y")) Bar" // Baz\nlet b = """\nQux "in"\n"""\nQuux')
        self.assertIn("Foo", swift)
        self.assertIn("Quux", swift)
        for w in ("Bar", "Baz", "Qux "):
            self.assertNotIn(w, swift)

    def test_expand_use(self):
        got = source.expand_use("a::{self, b::{C, d as e}, f::*}")
        self.assertEqual(got, [(["a"], "a"), (["a", "b", "C"], "C"), (["a", "b", "d"], "e"), (["a", "f"], "*")])

    def test_back_edge_is_the_light_one(self):
        edges = {("top", "mid"): 9, ("mid", "low"): 9, ("low", "top"): 1}
        back = graph.back_edges({"top", "mid", "low"}, edges)
        self.assertEqual(back, {("low", "top")})
        self.assertEqual(graph.layers({"top", "mid", "low"}, edges, back), {"low": 0, "mid": 1, "top": 2})

    def test_squarify_keeps_area(self):
        out = svg.squarify([("a", 6), ("b", 3), ("c", 1)], 0, 0, 100, 50)
        self.assertAlmostEqual(out["a"][2] * out["a"][3], 3000)
        self.assertAlmostEqual(sum(w * h for _, _, w, h in out.values()), 5000)

    def test_islands_do_not_chain(self):
        def pair(a, b, s):
            return {"a": a, "b": b, "strength": s}

        got = draw_islands.clusters([pair("a", "b", 0.9), pair("b", "c", 0.3), pair("c", "d", 0.9)])
        self.assertEqual(got, [["a", "b"], ["c", "d"]])


if __name__ == "__main__":
    unittest.main()
