# garenne サーバーの依存関係

関数を目的から探すときは [lib.rs の早見](../crates/garenne/src/lib.rs)、サーバーの操作を追うときは [server.rs の一覧](../crates/garenne/src/server.rs) を見る。
ここでは A が B の型や関数を参照するときに A → B と書く。実行時にデータが届く向きとは異なる場合がある。

## 操作と判断の境界

- **ワークフロー**。`server/flows.rs` → `flow`。次の操作を決めるのは `Flow::action`、その操作を実行するのは `flow_step`。例えば PR を進める条件は `gate::judge`、GitHub への問い合わせや再確認は `server/gate_steps.rs` から追う。
- **GitHub Actions の通知**。`server/runs.rs` → `runs`。定刻やブランチへの push で動くワークフローについて、通知する回の判定は `runs::fresh`、結果の取得と通知済みの記録は `server/runs.rs` にある。
- **セッションの開始と再開**。`server/relaunch.rs` → `server/start.rs`。同じ会話を再開できるかの確認は `resumable`、新規起動と共有する準備は `ready` にある。エージェント別の引数は `session` → `adapter` を追う。

サーバーが呼び出す側と呼ばれる側の両方になるのを防ぐため、`lib.rs` の `parts_do_not_use_the_server` は直下のほかのライブラリファイルから `server` への参照を検査する。

## 切り出しを検討するときの注意点（仮説）

- **記録の互換性**。`records::shapes` は `question::shape` などを集め、各記録は `records::Form` を返す。相互参照を減らすなら、形式を表す型と、全形式を集める処理を分けられそうだ。
- **作業場所と Git**。`worktree` は PR の状態を `task::PrState` で表す。git コマンドの実行だけを共通化するなら、PR の状態を扱う範囲まで含める必要があるか確認したい。
- **一時フォルダと削除**。`discard` は名前の生成に `session`、未送信の変更の確認に `worktree` を使う。削除直前の安全確認を残したまま、乱数の取得や Git の照会を分けられるか検討できる。
- **実行先**。`places` は SSH 接続先を `far::Host` で返し、`far` も `places` を使う。接続先の型とリモート実行を分けると、設定を読む側が実行処理を参照せずに済みそうだ。

## 現在の行数と依存数を調べる

リポジトリのルートで次を実行する。結果は実行時のコードに対応する。直下のモジュールごとに同名の Rust ファイルと同名フォルダ以下の Rust ファイルを合算し、空行、コメント、テストも行数に含める。

```sh
python3 - <<'PY'
from pathlib import Path
import re

src = Path("crates/garenne/src")
root = (src / "lib.rs").read_text(encoding="utf-8")
modules = set(re.findall(r"^(?:pub(?:\([^)]*\))? )?mod (\w+);", root, re.M))
refs = re.compile(r"\buse\s+crate::(\w+)|\bcrate::(\w+)::")
lines, outgoing = {}, {}
for name in sorted(modules):
    files = [src / (name + ".rs"), *(src / name).rglob("*.rs")]
    rows = [line for path in files for line in path.read_text(encoding="utf-8").splitlines()]
    lines[name] = len(rows)
    used = {a or b for row in rows if not row.lstrip().startswith("//")
            for a, b in refs.findall(row)}
    outgoing[name] = (used & modules) - {name}

print("モジュール\t行数\t出る側\t入る側\t相互参照の相手")
for name, targets in outgoing.items():
    sources = {other for other, deps in outgoing.items() if name in deps}
    print(name, lines[name], len(targets), len(sources),
          ", ".join(sorted(targets & sources)), sep="\t")
PY
```

出る側は参照先、入る側は参照元のモジュール数。同じ相手は何度使っても一度だけ数え、自分自身を除く。
`use crate::名前` と `crate::名前::` を行ごとに探す簡易集計で、テストの参照も含む。
行頭の空白を除いて `//` で始まる行は飛ばすが、行末のコメントや文字列にある記述も拾う。
`super`、`use crate::{...}`、複数行に分かれたパスや間接参照は追わない。分割の判断には、実際に使う型や関数も確認する。
