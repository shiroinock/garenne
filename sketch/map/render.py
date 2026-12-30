#!/usr/bin/env python3
"""measure.py の JSON から、絵(SVG)を書く。

    python3 sketch/map/render.py plan now.json -o plan.svg
    python3 sketch/map/render.py compare before.json now.json --theme dark -o compare.svg
"""

import argparse
import json

import draw_compare
import draw_islands
import draw_plan
import draw_strata

DRAW = {"plan": draw_plan.draw, "strata": draw_strata.draw, "islands": draw_islands.draw, "compare": draw_compare.draw}


def load(path):
    with open(path, encoding="utf-8") as f:
        d = json.load(f)
    if d.get("format") != 1:
        raise SystemExit(f"{path}: 読めない形(format が 1 ではない)")
    return d


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("kind", choices=sorted(DRAW))
    ap.add_argument("json", nargs="+", help="compare は、前と今の2つ。ほかは1つ")
    ap.add_argument("--theme", choices=("light", "dark"), default="light")
    ap.add_argument("-o", "--out", required=True)
    a = ap.parse_args()
    if len(a.json) != (2 if a.kind == "compare" else 1):
        ap.error("JSON の数が違う(compare は2つ、ほかは1つ)")
    text = DRAW[a.kind](*map(load, a.json), a.theme)
    with open(a.out, "w", encoding="utf-8") as f:
        f.write(text)


if __name__ == "__main__":
    main()
