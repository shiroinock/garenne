#!/bin/sh
# テストのあとに、残ったプロセスがあれば、どのテストのものかが分かるように出して失敗する。flake.nix の、garenne のテストのすぐあとに動かす。
# 残ったものがビルドの出力を開いていると、macOS の nix は、それが終わるまでビルドを終えない(10 分待っていた)。
#
# ビルドのユーザーは、同時に1つのビルドにしか使われないので、同じユーザーのもののうち、自分の先祖と子でないものが、残ったもの。
# 使い方: left-procs.sh [待つ秒数]
# 時間で決めるわけ:止めたものが、いつ終わり切るかを、知る方法が無い
set -eu
limit="${1:-10}"
case "$(id -un)" in
*nixbld*) ;;
*)
  # 人のユーザーで動かすと、関係のないものまで並ぶ
  echo "left-procs: nix のビルドのユーザーでないので、調べない" >&2
  exit 0
  ;;
esac
# 取れなかったことを、残ったものが無いことと取り違えないように、一覧を先に取り、自分が見えることを確かめる。
# 状態(stat)は別に取る:macOS の ps は空で出すことがあり、同じ行に並べると、うしろの欄が1つずれる。一覧のあとに取るので、
# その間に終わったものは、状態が Z か、状態の一覧に無い
left() {
  all="$(ps -A -ww -o pid= -o ppid= -o uid= -o args=)" || return 1
  stats="$(ps -A -o pid= -o stat=)" || return 1
  printf '%s\n--\n%s\n' "$stats" "$all" | awk -v me="$$" -v uid="$(id -u)" '
    $0 == "--" { listed = 1; next }
    !listed { state[$1] = $2; next }
    { pid = $1; parent[pid] = $2; user[pid] = $3; $1 = $2 = $3 = ""; args[pid] = $0 }
    END {
      if (!(me in parent)) exit 1
      for (p = me; p in parent && !(p in mine); p = parent[p]) mine[p] = 1
      for (p in parent) {
        # 終わって、回収を待つだけのもの(Z)は、出力を開いていない
        if (user[p] != uid || p in mine || !(p in state) || state[p] ~ /^Z/) continue
        # macOS が、ユーザーごとに裏で起動するもの(cfprefsd など)
        if (args[p] ~ /^ *\/(System|usr\/libexec|usr\/sbin)\//) continue
        # この関数が起動した ps と awk
        for (q = p; q in parent && q != me && q > 1; q = parent[q]);
        if (q != me) print p args[p]
      }
    }'
}
# 環境のうち、どのテストが起動したかが分かる2つだけを出す(ほかは出さない)
from() {
  if [ -r "/proc/$1/environ" ]; then tr '\0' '\n' <"/proc/$1/environ"; else ps -E -ww -o command= -p "$1" | tr ' ' '\n'; fi |
    grep -E '^(TEST_NAME|GARENNE_DATA_DIR)=' | tr '\n' ' '
}
while :; do
  if ! found="$(left)"; then
    echo "left-procs: プロセスの一覧を取れないので、残ったものがあるか分からない" >&2
    exit 1
  fi
  [ -n "$found" ] || exit 0
  [ "$limit" -gt 0 ] || break
  limit=$((limit - 1))
  sleep 1
done
echo "テストのあとに残ったプロセスがある。起動したテストで、終わる前に止める:" >&2
echo "$found" | while read -r pid args; do
  echo "- PID $pid: $args" >&2
  echo "  親・状態・始まった時刻: $(ps -o ppid= -o stat= -o lstart= -p "$pid" || echo "(もう終わった)")" >&2
  test="$(from "$pid" 2>/dev/null || true)"
  echo "  起動したテスト: ${test:-(環境から分からない)}" >&2
done
exit 1
