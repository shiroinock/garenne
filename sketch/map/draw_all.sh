#!/bin/sh
# garenne 自身を測って、絵を全部書き直す。PNG は、Playwright(Chromium)があるときだけ書く
#   sketch/map/draw_all.sh [今のコミット] [前のコミット]
set -eu
here=$(cd "$(dirname "$0")" && pwd)
now=${1:-HEAD}
before=${2:-$(git -C "$here" rev-list --first-parent "$now" | while read -r c; do
  if [ "$(git -C "$here" rev-list --count "$c..$now")" -ge 300 ]; then echo "$c"; break; fi
done)}
out=$here/out
mkdir -p "$out"
python3 "$here/measure.py" --repo "$here/../.." --rev "$now" -o "$out/now.json"
python3 "$here/measure.py" --repo "$here/../.." --rev "$before" -o "$out/before.json"
for theme in light dark; do
  for kind in plan strata islands; do
    python3 "$here/render.py" "$kind" "$out/now.json" --theme "$theme" -o "$out/$kind-$theme.svg"
  done
  python3 "$here/render.py" compare "$out/before.json" "$out/now.json" --theme "$theme" -o "$out/compare-$theme.svg"
done
if command -v node >/dev/null && node -e 'require("playwright")' 2>/dev/null; then
  node "$here/png.cjs" "$out"/*.svg
else
  echo "Playwright が無いので、PNG は書かない" >&2
fi
