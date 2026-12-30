"""『街並み』の並べ方と、数字と大きさの対応を確かめる。

    python3 -m unittest discover -s sketch/map/tests
"""

import math
import os
import re
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import city
import city_data
import layout
from test_map import BASE, ENV, Fixture

ALL = list(layout.WAYS)


def made_up(n=70):
    """大きさ・頼り合い・生まれた時がばらばらの、作りものの街(式で決めるので、いつも同じ)"""
    names = [f"m{i % 5}/f{i:02}.rs" for i in range(n)]
    links = {(names[i], names[(i * i + k) % max(1, i // 2 + 1)]): 1 + (i * k) % 7 for i in range(3, n) for k in (1, 3) if (i * i + k) % max(1, i // 2 + 1) != i}
    used = {p: sum(b == p for _, b in links) for p in names}
    uses = {p: sum(a == p for a, _ in links) for p in names}

    def snap(count):
        inside = set(names[:count])
        return {
            "files": {p: [10 + (i * 37) % 400 + (1500 if i % 23 == 0 else 0), used[p], i % 9, 0, uses[p]] for i, p in enumerate(names[:count])},
            "links": {e: c for e, c in links.items() if set(e) <= inside},
        }

    return {"buildings": [{"path": p, "district": p.split("/")[0], "kind": "rust"} for p in names], "snaps": [snap(n // 3), snap(n)], "together": {(names[1], names[2]): 0.8}}


class CityTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        r = cls.repo = Fixture(cls.tmp.name)
        r.commit(BASE)
        r.commit({"src/low.rs": BASE["src/low.rs"] + "pub fn more() {}\n" * 60})
        os.rename(os.path.join(r.dir, "src/far.rs"), os.path.join(r.dir, "src/away.rs"))
        r.commit({"src/lib.rs": BASE["src/lib.rs"].replace("far", "away"), "src/mid.rs": BASE["src/mid.rs"].replace("far", "away")})
        os.remove(os.path.join(r.dir, "src/hub/b.rs"))
        r.commit({"src/new.rs": "pub struct New;\n", "src/hub/a.rs": "use super::*;\npub(super) fn run_a() {}\n", "src/hub.rs": "mod a;\nuse a::*;\npub struct Core;\nfn start() { run_a(); }\n"})
        cls.g = city_data.gather(r.dir, "HEAD", 10, "見本", jobs=1)
        cls.city = city.city(cls.g, ALL, jobs=1)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def building(self, path):
        i = next(i for i, b in enumerate(self.city["buildings"]) if b[0] == path)
        return i, self.city["buildings"][i]

    def test_rename_keeps_the_building(self):
        names = [b[0] for b in self.city["buildings"]]
        self.assertIn("src/away.rs", names)
        self.assertNotIn("src/far.rs", names)
        _, b = self.building("src/away.rs")
        self.assertEqual(b[3][0][0], 0)  # 前の名前のときから、同じ建物

    def test_gone_and_new(self):
        self.assertEqual(self.building("src/hub/b.rs")[1][3][-1], [3])  # 4点めで無くなる
        self.assertEqual(self.building("src/new.rs")[1][3][0][0], 3)

    def test_numbers_make_the_size(self):
        """底の広さ=行数、高さ=頼られている数。どの時点でも"""
        for path, _, _, states in self.city["buildings"]:
            for s in states:
                if len(s) > 1:
                    _, code, used, _, _, _, w, d, h = s
                    self.assertAlmostEqual(w * d, max(code, layout.MIN_CODE), delta=0.02 * max(code, 16), msg=path)
                    self.assertAlmostEqual(h, layout.FLOOR * (1 + used), places=2)
        low = self.building("src/low.rs")[1][3][-1]
        self.assertEqual(low[1:4], [62, 1, 61])  # 行、頼られている数(試験は数えない)、関数と型

    def test_building_never_leaves_its_lot(self):
        """場所と向きは時点によらず1つだけ。どの時点の大きさも、敷地に収まる"""
        for way in ALL:
            boxes = self.city["plans"][way]["boxes"]
            self.assertEqual(len(boxes), len(self.city["buildings"]))
            for b, (*_, states) in zip(boxes, self.city["buildings"]):
                for s in states:
                    if len(s) > 1:
                        self.assertLessEqual(s[6], b[3] + 0.011)
                        self.assertLessEqual(s[7], b[4] + 0.011)

    def test_same_commit_same_city(self):
        tool = os.path.abspath(city.__file__)
        outs = set()
        for seed in ("1", "2"):
            out = os.path.join(self.tmp.name, f"{seed}.html")
            subprocess.run([sys.executable, tool, "--repo", self.repo.dir, "--name", "x", "-o", out], check=True, stdout=subprocess.DEVNULL, env={**ENV, "PYTHONHASHSEED": seed})
            with open(out, encoding="utf-8") as f:
                outs.add(f.read())
            self.assertEqual(city.load(out)["name"], "x")
            os.remove(out)
        self.assertEqual(len(outs), 1)

    def test_page_stands_alone(self):
        data = {"cities": [{**self.city, "name": "</script><b>"}]}
        text = city.page(data, "題<b>")
        self.assertEqual(text.count("</script>"), 2)
        self.assertNotIn("@@", text)
        self.assertIsNone(re.search(r"https?://|src=|@import|<link|fetch\(", text))


class LayoutTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.g = made_up()
        cls.town = layout.Town(cls.g)
        n = cls.town.n
        at = {p: i for i, p in enumerate(cls.town.names)}
        cls.last = (set(range(n)), {(at[a], at[b]): c for (a, b), c in cls.g["snaps"][-1]["links"].items()})
        cls.plans = {w: layout.arrange(cls.town, w, cls.last) for w in ALL}

    def test_no_overlap(self):
        for way, p in self.plans.items():
            b = p["boxes"]
            worst = min(layout.split(b[i], b[j])[0] for i in range(len(b)) for j in range(i + 1, len(b)))
            self.assertGreater(worst, 1.0, way)

    def test_roads_are_clear(self):
        p = self.plans["streets"]
        self.assertTrue(p["roads"])
        worst = min(layout.split(r, b)[0] for r, _ in p["roads"] for b in p["boxes"])
        self.assertGreater(worst, 0.9)
        # どの建物も、通りに面している
        for b in p["boxes"]:
            self.assertLess(min(layout.split(r, b)[0] for r, _ in p["roads"]), 1.7)

    def test_split(self):
        a = (0, 0, 0, 10, 10)
        self.assertAlmostEqual(layout.split(a, (12, 0, 0, 10, 10))[0], 2)
        self.assertLess(layout.split(a, (9, 0, math.pi / 4, 10, 10))[0], 0)
        self.assertTrue(layout.in_front((20, 0, 0, 10, 10), a))
        self.assertFalse(layout.in_front((-20, 0, 0, 10, 10), a))

    def test_order_draws_the_far_side_first(self):
        for p in self.plans.values():
            b, place = p["boxes"], {i: k for k, i in enumerate(p["order"])}
            self.assertEqual(sorted(p["order"]), list(range(len(b))))
            hs = [layout.height(u) for u in self.town.used]
            # 手前の建物が屋根を隠す組では、手前をあとに描く
            for i in range(len(b)):
                shape = layout.shadow(b[i], hs[i])
                for j in range(len(b)):
                    if i != j and layout._inside(layout.screen(*b[j][:2], hs[j]), shape) and layout.in_front(b[i], b[j]):
                        self.assertGreater(place[i], place[j])

    def test_related_are_nearer_than_grid(self):
        near = {w: p["score"]["near"] for w, p in self.plans.items()}
        for w in ("streets", "rings", "force"):
            self.assertLess(near[w], near["grid"], near)


if __name__ == "__main__":
    unittest.main()
