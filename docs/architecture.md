# garenne サーバーの依存関係

## 数え方

[lib.rs](../crates/garenne/src/lib.rs) 直下の 84 モジュールを対象に、tk-so37xl で一覧を追加した時点のコードを集計した。目的から関数を探すときは同ファイル冒頭の早見を参照。

- 各モジュールの `名前.rs` と `名前/` 以下の全 Rust ファイルを合算する。行数には空行、コメント、テストを含める。例えば `server` は [server.rs](../crates/garenne/src/server.rs) と配下の 42 ファイルを含む。クレート直下の関数や CLI の `main.rs` などは集計外。
- 行頭の空白を除いて `//` で始まる行を飛ばし、各行から `use crate::名前` または `crate::名前::` に一致する直下のモジュール名を拾う。自分自身を除き、同じ相手は参照回数によらず 1 と数える。A が B を使うと A の「出る側」と B の「入る側」に 1 ずつ加わる。
- テストだけの参照も含む。行末のコメントや文字列は区別せず、`super`、再公開経由の間接参照、複数行に分かれたパスなどは追わない。0 でも単独でビルドできるとは限らない。
- 上位は同数なら名前の昇順で 10 件まで。相互参照は直接両方向に使う組を 1 回だけ数える。3 モジュール以上を経由する循環は調べていない。

## 参照が多いモジュール

| 順位 | 入る側 | 数 | 出る側 | 数 |
|---:|---|---:|---|---:|
| 1 | `session` | 42 | `server` | 74 |
| 2 | `store` | 31 | `doctor` | 26 |
| 3 | `records` | 22 | `records` | 24 |
| 4 | `task` | 19 | `proto` | 20 |
| 5 | `worktree` | 19 | `screen` | 16 |
| 6 | `workflow` | 17 | `session` | 14 |
| 7 | `discard` | 16 | `stats` | 14 |
| 8 | `flow` | 16 | `queue` | 13 |
| 9 | `proto` | 14 | `review_cmd` | 12 |
| 10 | `routine` | 14 | `ticket` | 12 |

## 切り出しやすそうなまとまり（推測）

出る側が 0〜2 で、入る側の方が多いものから選んだ。相互参照がある場合は、どの型や処理を共有するか先に確認したい。

- **Codex との連携**（`codex`）は 3 か所から使われ、直下の他モジュールへの参照がない。CLI の探索や hook の引数をまとめて検討できそうだ。
- **Git の操作**（`worktree`）は 19 か所から使われ、出る先は `task` のみ。PR の状態を表す `task::PrState` と、git コマンドの実行を分けて考えられそうだ。
- **方針の読み取り**（`policy`）は 6 か所から使われ、参照先は `workflow` と `worktree`。変更ファイルに適用する規則の判定に絞れば、リポジトリの読み取りと分けやすそうだ。
- **一時フォルダと削除**（`discard`）は 16 か所から使われる。乱数を得る `session` と git を実行する `worktree` への依存を確認すれば、削除の安全確認を一か所に保ったまま検討できそうだ。
- **実行先の設定**（`places`）は 9 か所から使われる。唯一の参照先 `far` と相互参照があるので、SSH 接続先の型と設定の読み取りを一緒に検討したい。
- **ワークフロー定義**（`workflow`）は 17 か所から使われ、出る先は `session` と `records`。記録形式との相互参照を確認した上で、定義の読み取りと検査を候補にできそうだ。

## 絡んでいる所（推測）

- **操作の受付と実行**（`server`）は 74 モジュールを使う。配下を合算した影響が大きく、個々の操作を変える前に [操作別の一覧](../crates/garenne/src/server.rs) で対象を絞りたい。
- **記録の互換性**（`records`）は各記録の形式を集め、各記録も形式を表す型を使う。21 組の相互参照があり、形式の変更が広く及びそうだ。
- **セッションの起動**（`session`）は 42 か所から使われ、`adapter`、`environment`、`wrap` なども逆に使う。起動引数と共通の型を一緒に変えると確認範囲が広くなりそうだ。
- **要求と応答**（`proto`）は 20 モジュールを使い、`flow`、`queue`、`session` と相互に参照する。通信の型を変えると実行側の変更も必要になりそうだ。
- **質問と未読の管理**（`question`、`task`、`since`）は 3 者の各組で相互参照する。質問の状態と既読位置を別々に変更すると、再起動後の表示に影響しそうだ。
- **重い処理の順番**（`queue`）は入る側も出る側も 13。`far` と `monitor` の両方と相互に参照し、実行先の選択と画面への表示をまたいでいる。

## モジュール別の行数と依存数

| モジュール | 行数 | 出る側 | 入る側 |
|---|---:|---:|---:|
| [`access`](../crates/garenne/src/access.rs) | 830 | 6 | 1 |
| [`adapter`](../crates/garenne/src/adapter.rs) | 106 | 1 | 10 |
| [`ask`](../crates/garenne/src/ask.rs) | 582 | 3 | 9 |
| [`ask_stop`](../crates/garenne/src/ask_stop.rs) | 358 | 5 | 4 |
| [`ask_words`](../crates/garenne/src/ask_words.rs) | 870 | 6 | 2 |
| [`auth`](../crates/garenne/src/auth.rs) | 616 | 6 | 5 |
| [`blob`](../crates/garenne/src/blob.rs) | 206 | 2 | 3 |
| [`claude_tmp`](../crates/garenne/src/claude_tmp.rs) | 486 | 6 | 6 |
| [`client`](../crates/garenne/src/client.rs) | 462 | 8 | 6 |
| [`cloud`](../crates/garenne/src/cloud.rs) | 352 | 3 | 5 |
| [`codex`](../crates/garenne/src/codex.rs) | 360 | 0 | 3 |
| [`codex_gate`](../crates/garenne/src/codex_gate.rs) | 184 | 2 | 0 |
| [`discard`](../crates/garenne/src/discard.rs) | 795 | 2 | 16 |
| [`disk`](../crates/garenne/src/disk.rs) | 684 | 5 | 4 |
| [`doctor`](../crates/garenne/src/doctor.rs) | 733 | 26 | 2 |
| [`duties`](../crates/garenne/src/duties.rs) | 275 | 1 | 3 |
| [`environment`](../crates/garenne/src/environment.rs) | 396 | 5 | 5 |
| [`far`](../crates/garenne/src/far.rs) | 717 | 5 | 6 |
| [`far_serve`](../crates/garenne/src/far_serve.rs) | 458 | 5 | 0 |
| [`flow`](../crates/garenne/src/flow.rs) | 1762 | 7 | 16 |
| [`gate`](../crates/garenne/src/gate.rs) | 723 | 5 | 1 |
| [`git_gate`](../crates/garenne/src/git_gate.rs) | 412 | 3 | 3 |
| [`github`](../crates/garenne/src/github.rs) | 711 | 4 | 7 |
| [`leftover`](../crates/garenne/src/leftover.rs) | 325 | 4 | 2 |
| [`load`](../crates/garenne/src/load.rs) | 684 | 4 | 2 |
| [`mcp`](../crates/garenne/src/mcp.rs) | 528 | 7 | 0 |
| [`merge`](../crates/garenne/src/merge.rs) | 232 | 3 | 2 |
| [`models`](../crates/garenne/src/models.rs) | 284 | 2 | 2 |
| [`monitor`](../crates/garenne/src/monitor.rs) | 288 | 4 | 4 |
| [`naming`](../crates/garenne/src/naming.rs) | 192 | 5 | 3 |
| [`operate`](../crates/garenne/src/operate.rs) | 396 | 3 | 3 |
| [`pace`](../crates/garenne/src/pace.rs) | 538 | 2 | 5 |
| [`page`](../crates/garenne/src/page.rs) | 219 | 6 | 2 |
| [`permission`](../crates/garenne/src/permission.rs) | 595 | 8 | 4 |
| [`permit`](../crates/garenne/src/permit.rs) | 581 | 7 | 3 |
| [`phone`](../crates/garenne/src/phone.rs) | 509 | 3 | 7 |
| [`pick`](../crates/garenne/src/pick.rs) | 202 | 3 | 7 |
| [`places`](../crates/garenne/src/places.rs) | 626 | 1 | 9 |
| [`policy`](../crates/garenne/src/policy.rs) | 891 | 2 | 6 |
| [`process`](../crates/garenne/src/process.rs) | 710 | 3 | 13 |
| [`profile`](../crates/garenne/src/profile.rs) | 492 | 4 | 7 |
| [`proto`](../crates/garenne/src/proto.rs) | 829 | 20 | 14 |
| [`push`](../crates/garenne/src/push.rs) | 979 | 5 | 3 |
| [`question`](../crates/garenne/src/question.rs) | 1008 | 10 | 9 |
| [`queue`](../crates/garenne/src/queue.rs) | 2234 | 13 | 13 |
| [`recall`](../crates/garenne/src/recall.rs) | 405 | 4 | 1 |
| [`records`](../crates/garenne/src/records.rs) | 1193 | 24 | 22 |
| [`request`](../crates/garenne/src/request.rs) | 404 | 7 | 4 |
| [`review`](../crates/garenne/src/review.rs) | 1011 | 11 | 9 |
| [`review_cmd`](../crates/garenne/src/review_cmd.rs) | 163 | 12 | 0 |
| [`room`](../crates/garenne/src/room.rs) | 511 | 6 | 7 |
| [`routine`](../crates/garenne/src/routine.rs) | 550 | 5 | 14 |
| [`runner`](../crates/garenne/src/runner.rs) | 592 | 2 | 3 |
| [`runs`](../crates/garenne/src/runs.rs) | 262 | 1 | 3 |
| [`scope`](../crates/garenne/src/scope.rs) | 630 | 2 | 8 |
| [`screen`](../crates/garenne/src/screen.rs) | 1218 | 16 | 6 |
| [`server`](../crates/garenne/src/server.rs) | 16966 | 74 | 0 |
| [`session`](../crates/garenne/src/session.rs) | 1423 | 14 | 42 |
| [`setup`](../crates/garenne/src/setup.rs) | 773 | 11 | 7 |
| [`shared`](../crates/garenne/src/shared.rs) | 145 | 2 | 1 |
| [`since`](../crates/garenne/src/since.rs) | 1828 | 9 | 10 |
| [`skill_pack`](../crates/garenne/src/skill_pack.rs) | 79 | 1 | 1 |
| [`skills`](../crates/garenne/src/skills.rs) | 393 | 5 | 3 |
| [`skills_view`](../crates/garenne/src/skills_view.rs) | 114 | 2 | 2 |
| [`spare`](../crates/garenne/src/spare.rs) | 180 | 3 | 4 |
| [`spent`](../crates/garenne/src/spent.rs) | 249 | 1 | 4 |
| [`split`](../crates/garenne/src/split.rs) | 227 | 3 | 3 |
| [`stats`](../crates/garenne/src/stats.rs) | 1710 | 14 | 2 |
| [`status`](../crates/garenne/src/status.rs) | 84 | 0 | 0 |
| [`store`](../crates/garenne/src/store.rs) | 769 | 3 | 31 |
| [`subagents`](../crates/garenne/src/subagents.rs) | 261 | 2 | 4 |
| [`tailscale`](../crates/garenne/src/tailscale.rs) | 199 | 0 | 1 |
| [`target`](../crates/garenne/src/target.rs) | 604 | 4 | 1 |
| [`task`](../crates/garenne/src/task.rs) | 2568 | 9 | 19 |
| [`terms`](../crates/garenne/src/terms.rs) | 204 | 3 | 2 |
| [`ticket`](../crates/garenne/src/ticket.rs) | 1797 | 12 | 13 |
| [`trial`](../crates/garenne/src/trial.rs) | 444 | 4 | 5 |
| [`usage`](../crates/garenne/src/usage.rs) | 503 | 7 | 8 |
| [`verify`](../crates/garenne/src/verify.rs) | 753 | 9 | 4 |
| [`waits`](../crates/garenne/src/waits.rs) | 158 | 3 | 5 |
| [`windows`](../crates/garenne/src/windows.rs) | 1042 | 6 | 7 |
| [`workflow`](../crates/garenne/src/workflow.rs) | 998 | 2 | 17 |
| [`worktree`](../crates/garenne/src/worktree.rs) | 1300 | 1 | 19 |
| [`wrap`](../crates/garenne/src/wrap.rs) | 982 | 7 | 7 |

## 互いに使い合っている組（65 組）

右の各モジュールが左のモジュールと 1 組になる。逆順の重複を避けるため、名前が先に来る方を左に置いた。

| モジュール | 相互に参照する相手 |
|---|---|
| `adapter` | `session` |
| `ask` | `ask_words`、`task` |
| `ask_stop` | `records` |
| `ask_words` | `task` |
| `claude_tmp` | `disk` |
| `client` | `process`、`queue`、`wrap` |
| `cloud` | `ticket` |
| `discard` | `session` |
| `disk` | `trial` |
| `doctor` | `leftover` |
| `environment` | `session`、`setup` |
| `far` | `places`、`queue`、`setup` |
| `flow` | `proto`、`review` |
| `git_gate` | `windows` |
| `github` | `permit` |
| `load` | `monitor` |
| `monitor` | `queue` |
| `naming` | `ticket` |
| `operate` | `records` |
| `page` | `screen` |
| `permission` | `question` |
| `phone` | `records` |
| `pick` | `session` |
| `process` | `session` |
| `proto` | `queue`、`session` |
| `push` | `records`、`setup` |
| `question` | `records`、`request`、`since`、`task` |
| `queue` | `records`、`session` |
| `records` | `room`、`routine`、`scope`、`screen`、`session`、`setup`、`since`、`skills`、`store`、`subagents`、`task`、`ticket`、`usage`、`waits`、`workflow` |
| `routine` | `ticket` |
| `session` | `since`、`wrap` |
| `setup` | `terms` |
| `since` | `store`、`task`、`ticket`、`waits` |
| `windows` | `wrap` |
