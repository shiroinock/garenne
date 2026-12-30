#!/bin/sh
# 『街並み』の HTML と PNG を、out/ に全部書き直す(PNG は、Playwright の Chromium があるときだけ)
#   sketch/map/draw_city.sh <garenne のコミット> [比べるリポジトリの場所 …]
# よそのリポジトリは、記録とソースを読むだけ。組み立てもスクリプトも流さない。その HTML も out/ には残さない
set -eu
here=$(cd "$(dirname "$0")" && pwd)
rev=${1:-HEAD}
[ $# -gt 0 ] && shift
out=$here/out
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$out"
python3 "$here/city.py" --repo "$here/../.." --rev "$rev" --name garenne -o "$out/city.html" &
n=0
for repo in "$@"; do
  n=$((n + 1))
  python3 "$here/city.py" --repo "$repo" --steps 1 --ways streets -o "$tmp/$n.html" &
done
wait
command -v node >/dev/null && node -e 'require("playwright")' 2>/dev/null || { echo "Playwright が無いので、PNG は書かない" >&2; exit 0; }
shot() { node "$here/city_png.cjs" "$@"; }
last=$(python3 -c 'import sys; sys.path.insert(0, sys.argv[1]); import city; print(len(city.load(sys.argv[2])["marks"]) - 1)' "$here" "$out/city.html")
shot "$out/city.html" "$out/city-light.png"
shot "$out/city.html" "$out/city-dark.png" "theme=dark"
shot "$out/city.html" "$out/city-select.png" "sel=store"
shot "$out/city.html" "$out/city-time-1.png" "t=0"
shot "$out/city.html" "$out/city-time-2.png" "t=$((last / 2))"
cp "$out/city-light.png" "$out/city-time-3.png"
python3 "$here/city.py" --panels ways "$out/city.html" -o "$tmp/ways.html"
shot "$tmp/ways.html" "$out/city-ways.png"
if [ "$n" -gt 0 ]; then
  python3 "$here/city.py" --panels cities "$out/city.html" "$tmp"/[0-9].html -o "$tmp/cities.html"
  shot "$tmp/cities.html" "$out/city-compare.png" "" 2000 700
fi
