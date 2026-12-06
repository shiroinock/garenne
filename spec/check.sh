# garenne の設計のモデル(spec/*.qnt と spec/*.als)を検査する。
# 使い方: garenne-spec-check [spec のフォルダ]
#   省くと、パッケージに入れたモデル(GARENNE_SPEC_DIR)を検査する。無ければ ./spec
#
# Quint のモデル(*.qnt)は、型検査・試験(run ...Test)・乱択のシミュレーションで不変条件(inv)を確かめる。
# 試験もシミュレーションも種(seed)を固定しているので、何度流しても同じ結果になる。
# Alloy のモデル(*.als)は、全部の命令を流し、check は反例が無いこと、run は例があることを確かめる。
# expect を書いた命令は、その数(0 なら無い、1 ならある)に合うことを確かめる。

dir="${1:-${GARENNE_SPEC_DIR:-spec}}"
samples="${GARENNE_SPEC_SAMPLES:-100000}"
steps="${GARENNE_SPEC_STEPS:-40}"

# spec/ のモデルを全部流す。Quint のモジュールの名前はファイルの名前と同じにする
found=0
for file in "$dir"/*.qnt; do
  [ -e "$file" ] || continue
  found=1
  model="$(basename "$file" .qnt)"
  echo "== $model"
  quint typecheck "$file"
  quint test "$file" --main="$model" --seed=1
  quint run "$file" --main="$model" --invariant=inv \
    --max-samples="$samples" --max-steps="$steps" --seed=1
done

for file in "$dir"/*.als; do
  [ -e "$file" ] || continue
  found=1
  model="$(basename "$file" .als)"
  echo "== $model"
  out="$(mktemp -d)"
  trap 'rm -rf "$out"' EXIT
  # expect に合わない命令があると alloy6 は失敗で終わるが、どの命令かはこのあとの判定で出す
  status=0
  alloy6 exec -f -c '*' -o "$out/res" "$file" 2>&1 | tee "$out/log" || status=$?
  if [ ! -f "$out/res/receipt.json" ]; then
    echo "alloy6 が結果を書かなかった(構文の誤りなど): $file" >&2
    exit 1
  fi
  # receipt.json は命令の名前で引くので、同じ名前の命令があると片方の結果が消える。数で確かめる
  ran="$(grep -c -E '^[0-9]+\. +(check|run) ' "$out/log" || true)"
  kept="$(jq '.commands | length' "$out/res/receipt.json")"
  if [ "$ran" != "$kept" ]; then
    echo "同じ名前の命令がある(流した $ran、結果 $kept): $file" >&2
    exit 1
  fi
  # 期待に合わない命令の名前を並べる
  bad="$(jq -r '
    .commands | to_entries[]
    | .value as $c
    | (($c.solution // []) | length > 0) as $found
    | (if $c.expects == -1 then ($c.type == "run") else ($c.expects > 0) end) as $want
    | select($found != $want)
    | "\(.key)(\($c.type)): \(if $c.type == "check"
        then (if $found then "反例が見つかった" else "反例が見つからない" end)
        else (if $found then "例が見つかった" else "例が見つからない" end) end)"
  ' "$out/res/receipt.json")"
  rm -rf "$out"
  trap - EXIT
  if [ -n "$bad" ]; then
    echo "期待に合わない命令:" >&2
    echo "$bad" >&2
    exit 1
  fi
  if [ "$status" != 0 ]; then
    echo "alloy6 が失敗した(終了コード $status): $file" >&2
    exit 1
  fi
done

if [ "$found" = 0 ]; then
  echo "モデルが見つからない: $dir" >&2
  exit 1
fi
