"""交通の数え方・測っていない道・段の付け方・並べ方の切り替えを確かめる。

    python3 -m unittest discover -s sketch/map/tests

画面の計算は node、数える部品は Linux の rustc と LLVM の道具があるときだけ確かめる。
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path[:0] = [HERE, os.path.join(HERE, "traffic")]

import city
import collect
import layout
import net
import overlay_traffic
import render

NODE = shutil.which("node")


def town():
    """4棟だけの街:a.rs → b.rs は通った、a.rs → c.rs は測って 0、x.swift → y.swift は測っていない"""
    names = ["a.rs", "b.rs", "c.rs", "x.swift", "y.swift"]
    box = [[20.0 * i, 0.0 if i % 2 else 6.0, 0.0, 8.0, 8.0] for i in range(5)]
    return {
        "name": "t",
        "marks": [["0000000", "", ""], ["abcdef0", "", ""]],
        "buildings": [[n, 0, 0 if n.endswith("rs") else 1, [[0, 10, 1, 1, 0, 1, 8, 8, 6]]] for n in names],
        "links": [[0, 1, [[0, 2]]], [0, 2, [[0, 1]]], [3, 4, [[0, 1]]], [1, 2, [[0, 1], [1, None]]]],
        "plans": {"one": {"boxes": box, "roads": []}, "two": {"boxes": box[::-1], "roads": [[40.0, 3.0, 0.0, 100.0, 5.0, 0]]}},
    }


def numbers():
    return {
        "commit": "abcdef0123",
        "runs": 3,
        "kinds": [{"key": "unit", "title": "単体", "tests": 9}, {"key": "core", "title": "統合", "tests": 1}],
        "files": [["a.rs", 4, [2, 1], 3, [0, [1, 1, 1]], [0, 0]], ["b.rs", 2, [2, 0], 2, [0, 0], [0, 0]], ["c.rs", 5, [0, 0], 0, [0, 0], [0, 0]]],
        "roads": [["a.rs", 0, "b.rs", [[90, 100, 95], [5, 5, 5]], ["go"]], ["b.rs", 1, "a.rs", [[7, 7, 7], 0], ["t"]]],
        "flows": [
            ["b.rs", 0, 0, 1, "core", [0, [[9, 9000, 0, 2000]] * 3]],
            ["a.rs", 0, 1, 2, "core", [0, [[3, 3000, 3, 2000]] * 3]],
            ["a.rs", 0, 0, 2, "core", [0, [[3, 300, 0, 150]] * 3]],
            ["a.rs", 1, 1, 2, "core", [0, [[50, 9, 0, 1]] * 3]],
            ["b.rs", 0, 1, 0, "inbox/*.jsonl", [0, [[4, 400, 4, 120]] * 3]],
        ],
    }


class AttachTest(unittest.TestCase):
    def setUp(self):
        self.d = overlay_traffic.attach(town(), numbers())
        self.roads = {(r[0], r[1]): r for r in self.d["roads"] if len(r) == 5}

    def test_counted_zero_and_unmeasured_are_different(self):
        self.assertEqual(self.roads[(0, 1)][2:4], [1, [[95, 90, 100], 5]])  # 真ん中と揺れ
        self.assertEqual(self.roads[(0, 2)][2:4], [1, [0, 0]])  # 測ったが、通らなかった
        self.assertEqual(self.roads[(3, 4)][2:4], [0, [0, 0]])  # 測っていない
        self.assertNotIn((1, 2), self.roads)  # その時点では、もう頼っていない

    def test_calls_from_tests_are_not_roads(self):
        self.assertNotIn((1, 0), self.roads)
        self.assertEqual(self.d["buildings"]["0"][4], [7, 0])

    def test_mouth_has_width(self):
        ask, answer = sorted((r for r in self.d["roads"] if len(r) == 6), key=lambda r: r[0])
        self.assertEqual((ask[:2], ask[3], ask[5]), ([0, 1], [0, 3], ["core", "頼み", 1000, 2000]))
        self.assertEqual((answer[:2], answer[5]), ([1, 0], ["core", "答え", 100, 150]))
        self.assertEqual(self.d["buildings"]["1"][5], [["inbox/*.jsonl", 4, 100, 120]])

    def test_other_commit_has_no_traffic(self):
        self.assertIsNone(overlay_traffic.attach(town(), {**numbers(), "commit": "ffffff"}))

    def test_every_way_carries_the_same_roads(self):
        self.assertEqual(set(self.d["nets"]), {"one", "two"})
        for way, n in self.d["nets"].items():
            self.assertEqual(len(n["routes"]), len(self.d["roads"]))
            boxes = town()["plans"][way]["boxes"]
            for (a, b, *_), route in zip(self.d["roads"], n["routes"]):
                pts = []
                for s in route:  # 線どうしが、端でつながっている
                    line = n["lines"][abs(s) - 1]
                    p = list(zip(line[::2], line[1::2]))[:: 1 if s > 0 else -1]
                    self.assertTrue(not pts or pts[-1] == p[0])
                    pts += p
                for box, p in ((boxes[a], pts[0]), (boxes[b], pts[-1])):
                    self.assertLess(layout.split(box, (*p, 0, 0, 0))[0], 0.2)

    def test_same_input_same_output(self):
        self.assertEqual(json.dumps(self.d), json.dumps(overlay_traffic.attach(town(), numbers())))


class NetTest(unittest.TestCase):
    def test_streets_stay_on_the_streets(self):
        boxes = [(0, 8, 0, 10, 10), (50, -8, 0, 10, 10), (30, 40, 0, 10, 10)]
        roads = [(25, 0, 0, 70, 5), (40, 25, 1.5708, 45, 5)]
        n = net.weave(boxes, roads, [(0, 1), (1, 2)])
        for line in n["lines"]:
            for p in zip(line[::2], line[1::2]):
                on = min(layout.split(r, (*p, 0, 0, 0))[0] for r in roads)
                wall = min(abs(layout.split(b, (*p, 0, 0, 0))[0]) for b in boxes)
                self.assertTrue(on <= 0.1 or wall <= 0.1, p)

    def test_gaps_go_around_buildings(self):
        boxes = [(0, 0, 0, 10, 10), (30, 0, 0, 10, 40), (60, 0, 0, 10, 10)]
        n = net.weave(boxes, [], [(0, 2), (2, 0)])
        self.assertEqual(n["routes"][1], [-s for s in reversed(n["routes"][0])])
        pts = [p for s in n["routes"][0] for p in zip(n["lines"][abs(s) - 1][::2], n["lines"][abs(s) - 1][1::2])]
        self.assertGreater(max(abs(y) for _, y in pts), 20)


@unittest.skipUnless(NODE, "node が無い")
class ScaleTest(unittest.TestCase):
    def js(self, code, *data):
        script = f"const t = require({json.dumps(os.path.join(HERE, 'overlay_traffic.js'))}); const D = JSON.parse(process.argv[1]); console.log(JSON.stringify({code}));"
        return json.loads(subprocess.run([NODE, "-e", script, json.dumps(data)], check=True, capture_output=True, text=True).stdout)

    def test_level_is_four_times_a_step(self):
        self.assertEqual(self.js("[0,1,3,4,15,16,4096,1e12,0.2].map(t.level)"), [0, 1, 1, 2, 2, 3, 7, 12, 1])

    def test_kerb_grows_with_bytes(self):
        self.assertEqual(self.js("[0,64,256,1024].map(t.kerb).map((v) => +v.toFixed(2))"), [0, 1.6, 3.2, 4.8])

    def test_ways_to_put_kinds_together(self):
        self.assertEqual(self.js("[t.blend([[95,90,100],5],[100,5],-1,'sum'), t.blend([[95,90,100],5],[100,5],1,'sum'), t.blend([95,5],[100,5],-1,'even')]"), [100, 5, 9750])

    def test_pile_keeps_unmeasured_apart(self):
        d = overlay_traffic.attach(town(), numbers())
        p = self.js("(() => { const p = t.pile(D[0], 'two', { kind: -1, mix: 'sum' }); return { all: D[0].roads.map((r, i) => D[0].nets.two.routes[i].map((s) => [p.go[Math.abs(s) - 1] + p.come[Math.abs(s) - 1], p.unseen[Math.abs(s) - 1], p.idle[Math.abs(s) - 1]])) }; })()", d)["all"]
        at = {(r[0], r[1], len(r)): p[i] for i, r in enumerate(d["roads"])}
        self.assertTrue(all(v > 0 for v, _, _ in at[(0, 1, 5)]))
        self.assertEqual(at[(0, 2, 5)][-1], [0, 0, 1])  # c の戸口は、測って 0
        self.assertEqual(at[(3, 4, 5)][0], [0, 1, 0])  # x の戸口は、測っていない

    def test_lists(self):
        d = overlay_traffic.attach(town(), numbers())
        self.assertEqual(self.js("[t.busiest(D[0], { kind: -1, mix: 'sum' }, 5).length, t.closed(D[0], { kind: -1 }), t.closed(D[0], { kind: 1 })]", d), [1, [[2, 5]], [[2, 5], [1, 2]]])
        self.assertEqual(self.js("t.oddRoads([[10, 5], [20, 500], [900, 2], [800, 400]])"), {"tight": 1, "loose": 2})


class MethodsTest(unittest.TestCase):
    def test_every_method_is_in_the_list(self):
        with open(os.path.join(HERE, "METHODS.md"), encoding="utf-8") as f:
            text = f.read()
        for key in [*layout.WAYS, *city.OVERLAYS, *render.DRAW]:
            self.assertIn(f"`{key}`", text)
            if key in city.OVERLAYS:
                self.assertTrue(os.path.exists(os.path.join(HERE, f"overlay_{key}.js")))

    def test_first_way_is_streets(self):
        self.assertEqual(next(iter(layout.WAYS)), "streets")


class PathTest(unittest.TestCase):
    def test_paths_lose_what_differs_by_machine(self):
        for path, want in (("/tmp/x/data/inbox/lead.jsonl", "inbox/*.jsonl"), ("/a/data/tasks/12/events.jsonl", "tasks/*/events.jsonl"), ("/a/data/slots-root.tmp12-0", "slots-root"), ("/a/data/ask-zuziorqz.in (deleted)", "ask-*.in"), ("/etc/passwd", None)):
            self.assertEqual(collect.pattern(path), want)

    def test_committed_numbers_hold_no_paths(self):
        with open(os.path.join(HERE, "traffic", "garenne.json"), encoding="utf-8") as f:
            text = f.read()
        self.assertIsNone(re.search(r'"/|/home/|/tmp/|/nix/', text))


FIXTURE = {
    "crates/x/src/main.rs": """mod far;
mod shape;
use shape::{Round, Shape, Square};
macro_rules! twice { ($e:expr) => { $e; $e; } }
fn helper(n: u32) -> u32 { far::one(n) }
fn main() {
    let _ = far::one(1) + far::two(2);
    twice!(far::one(3));
    let all: Vec<Box<dyn Shape>> = vec![Box::new(Round), Box::new(Square), Box::new(Round)];
    let _: u32 = all.iter().map(|s| s.area()).sum();
    let _: Vec<u32> = [1, 2, 3, 4].into_iter().map(far::two).collect();
    far::apply(|| { shape::plain(); });
    helper(1);
    if std::env::args().count() > 9 { shape::never(); }
    unsafe { kill(std::process::id() as i32, 9) };
}
unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
""",
    "crates/x/src/far.rs": "pub fn one(n: u32) -> u32 { n }\npub fn two(n: u32) -> u32 { one(n) + one(n) }\npub fn apply(f: impl Fn()) { f(); f(); f(); }\n",
    "crates/x/src/shape.rs": """pub trait Shape { fn area(&self) -> u32; }
#[derive(Clone)]
pub struct Round;
pub struct Square;
impl Shape for Round { fn area(&self) -> u32 { plain() } }
impl Shape for Square { fn area(&self) -> u32 { 1 } }
pub fn plain() -> u32 { 3 }
pub fn never() {}
""",
}


@unittest.skipUnless(sys.platform == "linux" and os.uname().machine == "x86_64" and all(map(shutil.which, ("rustc", "cc", "nm", "readelf", "llvm-symbolizer"))), "Linux の rustc と LLVM の道具が無い")
class CountTest(unittest.TestCase):
    def test_known_program_is_counted_exactly(self):
        """同じ行に2つ・マクロ・トレイト・関数を渡す・クロージャの中・SIGKILL で終わる、のどれも、数えたとおりになる"""
        with tempfile.TemporaryDirectory() as tmp:
            root = os.path.realpath(tmp)
            for p, text in FIXTURE.items():
                os.makedirs(os.path.dirname(os.path.join(root, p)), exist_ok=True)
                with open(os.path.join(root, p), "w", encoding="utf-8") as f:
                    f.write(text)
            exe = os.path.join(root, "x")
            subprocess.run(["rustc", "--edition=2024", "-Cdebuginfo=line-tables-only", *collect.instrument(root), os.path.join(root, "crates/x/src/main.rs"), "-o", exe], check=True, env={**os.environ, "RUSTC_BOOTSTRAP": "1"}, capture_output=True)
            tables, table = collect.tabulate(root, root, [exe])
            subprocess.run([exe])
            calls, _, odd = collect.gather(os.path.join(root, "raw"), tables)
            got = {}
            for (a, b), n in calls.items():
                if a and a[0] != b[0]:
                    k = (os.path.basename(a[0]), b[2])
                    got[k] = got.get(k, 0) + n
            self.assertEqual(got, {("main.rs", "one"): 4, ("main.rs", "two"): 5, ("main.rs", "apply"): 1, ("main.rs", "area"): 3, ("main.rs", "plain"): 3})
            self.assertEqual(odd["lost"], 0)
            self.assertIn("never", {f[2] for f in table})  # 通らなかった関数も、あることは分かる


if __name__ == "__main__":
    unittest.main()
