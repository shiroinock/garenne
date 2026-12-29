#!/usr/bin/env bash
# キャッシュの確かめ用(main には入れない)
#   cache-probe.sh change good|damaged|other-key <フォルダ>
#   cache-probe.sh build good|damaged|other-key <フォルダ>
set -euo pipefail
cd "$(dirname "$0")/.."
how="$2" dir="$3"
case "$1" in
change)
  ls -la "$dir"
  case "$how" in
  good) ;;
  damaged) # どの部品も、圧縮した中身のまん中の1バイトを変える(署名と narinfo はそのまま)
    for f in "$dir"/nar/*; do
      python3 - "$f" <<'P'
import sys
p=sys.argv[1];b=bytearray(open(p,'rb').read());b[len(b)//2]^=1;open(p,'wb').write(b)
P
    done ;;
  other-key) # 同じ名前の、別の鍵で署名し直す
    name="$(cut -d: -f1 .github/nix-cache.pub)"
    nix key generate-secret --key-name "$name" > /tmp/other.key
    cp -R "$dir" /tmp/unsigned
    sed -i '/^Sig: /d' /tmp/unsigned/*.narinfo
    paths="$(sed -n 's/^StorePath: //p' /tmp/unsigned/*.narinfo)"
    # shellcheck disable=SC2086
    nix store sign --store "file:///tmp/unsigned" --key-file /tmp/other.key $paths
    rm -rf "$dir"; mv /tmp/unsigned "$dir"
    grep -h '^Sig: ' "$dir"/*.narinfo | cut -c1-40 ;;
  esac ;;
build)
  args=(); while IFS= read -r a; do args+=("$a"); done < <(scripts/ci-cache.sh args "$dir")
  start=$SECONDS
  nix build .#ci-deps --print-build-logs "${args[@]}" 2>&1 | tee /tmp/build.log | grep -E "^(copying|building)|error|warning|signature|hash mismatch" | cut -c1-200 || true
  [ -e result ] || { echo "組み立てられていない"; exit 1; }
  took=$((SECONDS - start)); bad=0
  # 入った部品が、キャッシュから来たもの(うちの署名つき)か、ここで組み立てたもの(ultimate)か
  while read -r p; do
    nix path-info --json --json-format 1 "$p" | python3 -c "
import json,sys
d=json.load(sys.stdin);k,v=next(iter(d.items()))
s=[x.split(':')[0] for x in v.get('signatures',[])]
print('ultimate' if v.get('ultimate') else 'copied', s, k.split('-',1)[1])" | tee -a /tmp/from
  done < <(sed -n 's/^StorePath: //p' "$dir"/*.narinfo)
  if [ "$how" = good ]; then ! grep -q '^ultimate' /tmp/from || bad=1; else ! grep -q '^copied' /tmp/from || bad=1; fi
  echo "RESULT $how took=${took}s copied=$(grep -c '^copied' /tmp/from || true) built=$(grep -c '^ultimate' /tmp/from || true) ok=$([ $bad = 0 ] && echo yes || echo NO)"
  exit $bad ;;
esac
