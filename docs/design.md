# garenne の設計を操作から読む

対象は [cb040d2f](https://github.com/shiroinock/garenne/tree/cb040d2ff46a5c4dd4a7d2142ed67a6d6f83e876/crates/garenne/src) の `crates/garenne/src/`。以下のパスと行番号はここを基準にする。ただし、関数へのリンクと、「取り出した」と書いた行は、そのあとの main に合わせて直している。[#318](https://github.com/shiroinock/garenne/pull/318) の目的別一覧と依存集計を参照し、実際の宣言と処理はこの版で調べた。

例えば「チケットからタスクリードを始める」なら、[操作 13](#主要な操作) から読む。
`ticket start` はチケット、資源、タスク、セッションを横断する。
開始を許す条件を変えるなら `access` や `room`、失敗時に何を戻すかなら `server/task_new.rs`、PTY との通信なら `server/pty.rs` を調べる。
この違いを保ったまま、同じ操作に必要な変更を追えるようにするのが分割案の評価基準になる。

- [操作別の一覧](#主要な操作) と [CLI・API・自動処理の索引](#インターフェースからの索引)
- [モジュール別の対応表](#4-モジュールを二つの軸で見る)
- [変更の候補](#7-最初の一歩)

## 1. 三つの軸と依存の決まり

### レイヤー

処理がどの種類の責任を持つかで分ける。
D（ドメイン）は型と判断、U（ユースケース）は操作の順序と失敗時の処理を表す。
I（インフラ）はファイル、時計、プロセス、ネットワークなどとのやり取りを受け持つ。
F（インターフェース）は CLI、通信、画面、hook の要求を解釈し、結果を利用者に返す。

### ドメイン

何についての言葉や制約を共有するかで分ける。例えば「選択済み」はチケット、「マージを許可した変更」は質問と許可に属する。
各ドメインには判断のほか、その判断を使う操作、保存、表示がある。
以下で「ドメイン層」と書いた場合だけ、純粋な型と決まりを置く D を指す。

### ユースケース

誰かが目的を持って開始し、結果を確認できる操作を一つとする。サーバーが時刻や状態変化を受けて始める処理も含める。
CLI とスマホが同じ結果を求める場合は合流先を調べ、一つにまとめる。
一方、同じ `Op::Ticket` でも既存タスクに渡す操作と新しいリードを起動する操作では、失敗時に戻す状態が違うため区別する。

### 目標とする参照方向

| 参照元 | 参照してよいもの | 境界の例 |
|---|---|---|
| D | D の型・純粋な関数 | 時刻、PR の状態、利用量は値で受け取る。時計やファイルを読まない |
| U | D、U 内の操作と外部機能の契約 | チケットを渡す順序を決める。必要な保存や起動の契約は U 側に置く |
| I | D の値、U が定めた契約 | git、gh、PTY、JSONL から契約に沿った値を返す。開始の可否は決めない |
| F | U の操作、D の入力・結果の型 | CLI や画面の入力を変換し、結果を表示する。保存先を直接選ばない |
| 起動時の接続処理 | F、I、U、D | サーバー起動時だけ具体的な実装を選び、操作に渡す |

同じ層の内部で協力してよい。異なるドメイン間は必要な値や操作を明示し、相互参照を増やさない。
**下書きからの補足**として、I と F は同じ外側に並べ、起動時の接続を別記した。
実行時には U から保存を依頼しても、Rust の参照は I から U のトレイトへ向けられる。単純な取得なら関数引数でもよい。
現状の `server::serve` は具体的な保存先と通信の両方を用意するため、この表は目標であり現状の保証ではない。

## 2. ドメインと中心の型

下書きの八つに「端末」を加えた。スマホの登録解除や操作権の変更は、セッションのロールを変えずに実行できるため。
通知と既読位置は配達履歴の再現に関わるので「記録と互換」に含めた。表の短い名前を以降でも使う。

| ドメイン | 対象 | 中心の型 | 主なモジュール |
|---|---|---|---|
| セッション | エージェントの起動、会話、ロール、終了 | `SessionRec`, `Agent`, `Role`, `Launch` | session, adapter, subagents, server/start |
| チケット | 依頼の選択、割当、完了、定期作成 | `Ticket`, `State`, `Move`, `RoutineAct` | ticket, cloud, routine, server/tickets |
| タスク（ワークフローを含む） | 作業場所、PR、決定と進行状態 | `TaskRec`, `PlannedPr`, `Workflow`, `Flow`, `Action` | task, worktree, workflow, flow, gate |
| 質問と許可（質問） | 回答、許可の範囲と失効 | `Question`, `Answer`, `Form`, `Permit`, `Table` | question, ask, permission, permit, scope |
| レビューと動作確認（レビュー） | 差分、指摘、実行結果と証拠 | `Reviewer`, `Finding`, `Evidence`, `Verdict` | review, verify, request, server/steps |
| 記録と互換（記録） | 通知、未読位置、保存形式と旧版の互換性 | `Notice`, `Store`, `Marks`, `Shapes` | proto, store, since, records |
| 実行の資源（資源） | 順番、空き、利用量、実行先 | `Job`, `Queue`, `AgentUsage`, `Place`, `Look` | queue, usage, places, room |
| 設定 | モデル候補、方針、外部設定、skill | `Profile`, `Assignment`, `Policy`, `Feature` | profile, policy, setup, skills |
| 端末 | スマホの登録・権限・通知先と画面接続 | `Device`, `Stage`, `Address`, `ScreenOp` | phone, operate, push, screen |

## 3. ユースケース

**116 件**。主要 51 件と補足 65 件の番号付きの行を数えた。補足では一覧・編集など、同じ対象の管理操作を一行にまとめた。
番号は調査用で、操作の実行順や優先度を表さない。通信の確認応答や再送は元の操作に含め、別に起動できる復旧処理は独立させた。
開始者は代表例で、権限を網羅した表ではない。メインはメインエージェント、リードはタスクリード、サブはサブエージェント、定期はサーバーの定期処理。
CLI は先頭の `garenne` を省いた。関数は調べる場所を示し、複数経路の合流先や分岐先も並べた。表の各行が常に全関数を順番に呼ぶとは限らない。

### 主要な操作

| 番号 | 目的 | 開始者 | コマンド・操作・契機 | 手順のファイルと関数 | ドメイン | インフラ |
|---:|---|---|---|---|---|---|
| 1 | セッションを起動する | 人・リード | start、画面 Start | [`server/start.rs` の `start`](../crates/garenne/src/server/start.rs#L48) | セッション・設定 | 認証 CLI、PTY、セッション記録 |
| 2 | 指定した環境で起動する | 人・リード | start --in、MCP start_session | [`server/start.rs` の `start_in`](../crates/garenne/src/server/start.rs#L7)、[`server/start.rs` の `start`](../crates/garenne/src/server/start.rs#L48) | セッション・設定 | 環境設定、PTY |
| 3 | シェルから起動したエージェントを登録する | 人 | シェルのラッパー | [`wrap.rs` の `adopt`](../crates/garenne/src/wrap.rs#L531)、[`server/adopt.rs` の `adopt`](../crates/garenne/src/server/adopt.rs#L17) | セッション・設定 | PTY、セッション記録 |
| 4 | 稼働中の一覧を取得する | 人・メイン | sessions | [`server/sessions.rs` の `views`](../crates/garenne/src/server/sessions.rs#L96) | セッション・資源 | PTY 一覧、セッション記録 |
| 5 | ロールを変更する | 人・メイン・リード | role、画面 SetRole | [`server/roles.rs` の `set_role`](../crates/garenne/src/server/roles.rs#L6) | セッション・タスク | セッション記録、ラッパー |
| 6 | 同じ会話を再開する | 人 | relaunch、画面 Relaunch | [`server/relaunch.rs` の `relaunch_session`](../crates/garenne/src/server/relaunch.rs#L69)、[`server/relaunch.rs` の `prepare`](../crates/garenne/src/server/relaunch.rs#L514)、[`server/relaunch.rs` の `again`](../crates/garenne/src/server/relaunch.rs#L547) | セッション・設定 | プロセス、PTY、CLI |
| 7 | セッションを停止する | 人 | stop、画面 Stop | [`server/sessions.rs` の `stop`](../crates/garenne/src/server/sessions.rs#L286) | セッション・タスク | PTY Kill、セッション記録 |
| 8 | 圧縮後に依頼を再提示する | エージェントの hook | remind | [`server/remind.rs` の `remind`](../crates/garenne/src/server/remind.rs#L19) | セッション・タスク | サーバー通信、タスク記録 |
| 9 | チケットを登録する | 人・エージェント | ticket add、画面 TicketAdd | [`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275)、[`ticket.rs` の `add`](../crates/garenne/src/ticket.rs#L1317) | チケット・設定 | Git、チケット記録 |
| 10 | チケットを選択する | 人 | ticket pick、画面 TicketPick、スマホ pick | [`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275)、[`server/tickets.rs` の `shift`](../crates/garenne/src/server/tickets.rs#L722) | チケット・記録 | チケット記録、通知 |
| 11 | 既存タスクに仕事を渡す | メイン | ticket give | [`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275)、[`server/tickets.rs` の `send_as`](../crates/garenne/src/server/tickets.rs#L850) | チケット・タスク | チケット記録、通知 |
| 12 | リードが仕事を引き取る | リード | ticket take | [`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275)、[`server/task_new.rs` の `make_task`](../crates/garenne/src/server/task_new.rs#L158) | チケット・タスク | Git、タスク記録 |
| 13 | チケットからタスクリードを起動する | 人・メイン | ticket start | [`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275)、[`server/room.rs` の `check_room`](../crates/garenne/src/server/room.rs#L137)、[`server/task_new.rs` の `task_new`](../crates/garenne/src/server/task_new.rs#L33) | チケット・タスク・資源・セッション | Git、PTY、チケット記録 |
| 14 | クラウドへの依頼文を取得する | メイン・人 | ticket cloud | [`server/cloud.rs` の `ask_cloud`](../crates/garenne/src/server/cloud.rs#L50)、[`cloud.rs` の `prompt`](../crates/garenne/src/cloud.rs#L232) | チケット・資源 | GitHub、チケット記録 |
| 15 | チケットを完了にする | リード・人 | ticket done | [`server/tickets.rs` の `ticket_op`](../crates/garenne/src/server/tickets.rs#L167)、[`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275) | チケット・タスク | チケット記録、PR 指定時は gh |
| 16 | 定刻に仕事を登録する | 定期 | watch_routines | [`server/routines.rs` の `tick`](../crates/garenne/src/server/routines.rs#L106)、[`server/routines.rs` の `write_ticket`](../crates/garenne/src/server/routines.rs#L265) | チケット・資源・設定 | 時計、設定、チケット記録 |
| 17 | 作業場所とタスクを作成する | 人・メイン | task new | [`server/task_new.rs` の `task_new_asked`](../crates/garenne/src/server/task_new.rs#L6)、[`server/task_new.rs` の `task_new`](../crates/garenne/src/server/task_new.rs#L33)、[`server/task_new.rs` の `make_task`](../crates/garenne/src/server/task_new.rs#L158) | タスク・セッション・資源 | Git worktree、PTY |
| 18 | タスクの詳細を表示する | 人・リード | task show、画面 Task | [`task_cmd.rs` の `task_cmd`](../crates/garenne/src/task_cmd.rs#L11)、[`server/tasks.rs` の `task_op`](../crates/garenne/src/server/tasks.rs#L24)、[`server/page.rs` の `task_page`](../crates/garenne/src/server/page.rs#L13) | タスク・記録 | タスク記録、通知履歴 |
| 19 | PR を計画する | リード | task pr plan、MCP plan_pr | [`server/tasks.rs` の `task_act`](../crates/garenne/src/server/tasks.rs#L193)、[`task.rs` の `plan_for`](../crates/garenne/src/task.rs#L965) | タスク・チケット | タスク記録 |
| 20 | 既存の PR を関連付ける | リード | task pr link | [`server/tasks.rs` の `task_act`](../crates/garenne/src/server/tasks.rs#L193)、[`task.rs` の `link`](../crates/garenne/src/task.rs#L1011) | タスク・チケット | gh、タスク記録 |
| 21 | ワークフローを開始する | リード | task flow start | [`server/flows.rs` の `flow_act`](../crates/garenne/src/server/flows.rs#L6)、[`server/flows.rs` の `kick_flow`](../crates/garenne/src/server/flows.rs#L249) | タスク・設定 | 定義ファイル、タスク記録 |
| 22 | 次のステップを実行する | サーバー | 開始・再開後 | [`flow.rs` の `action`](../crates/garenne/src/flow.rs#L1151)、[`server/flows.rs` の `flow_step`](../crates/garenne/src/server/flows.rs#L630)、[`server/steps.rs` の `script_step`](../crates/garenne/src/server/steps.rs#L314) | タスク・資源・レビュー | コマンド、ログ |
| 23 | 作業ステップの完了を報告する | リード | task flow done、MCP finish_step | [`server/flows.rs` の `flow_act`](../crates/garenne/src/server/flows.rs#L6)、[`server/flows.rs` の `kick_flow`](../crates/garenne/src/server/flows.rs#L249) | タスク・記録 | タスク記録、Git |
| 24 | PR を提出する | サーバー | PR 作成ステップ | [`server/gate_steps.rs` の `open_pr_step`](../crates/garenne/src/server/gate_steps.rs#L191)、[`server/gate_steps.rs` の `open_pr`](../crates/garenne/src/server/gate_steps.rs#L98) | タスク・レビュー | git push、gh |
| 25 | マージ前の条件を検査する | サーバー | 判定ステップ | [`server/gate_steps.rs` の `gate_step`](../crates/garenne/src/server/gate_steps.rs#L483)、[`gate.rs` の `judge`](../crates/garenne/src/gate.rs#L92) | タスク・レビュー・質問 | gh、時計 |
| 26 | 許可を確認してマージする | サーバー | マージステップ | [`server/merge_steps.rs` の `merge_step`](../crates/garenne/src/server/merge_steps.rs#L163)、[`server/merge_steps.rs` の `ready`](../crates/garenne/src/server/merge_steps.rs#L38)、[`github.rs` の `merge`](../crates/garenne/src/github.rs#L502) | タスク・質問・レビュー | gh、タスク記録 |
| 27 | 決定を記録する | メイン・リード | decision add | [`server/tasks.rs` の `decide`](../crates/garenne/src/server/tasks.rs#L934)、[`task.rs` の `decide`](../crates/garenne/src/task.rs#L1342) | タスク・記録 | 決定の索引、タスク記録 |
| 28 | 作業場所を片付ける | 人・リード | task clean、定期 watch_tasks | [`server/cleanup.rs` の `clean_task`](../crates/garenne/src/server/cleanup.rs#L117)、[`server/cleanup.rs` の `leftovers_of`](../crates/garenne/src/server/cleanup.rs#L49) | タスク・セッション・記録 | Git、PTY、ファイル |
| 29 | 人に質問する | エージェント | ask、MCP ask_human | [`server/questions.rs` の `question_op`](../crates/garenne/src/server/questions.rs#L117)、[`question.rs` の `add`](../crates/garenne/src/question.rs#L387) | 質問・記録 | 質問記録 |
| 30 | 操作の許可を求める | エージェント | ask permit | [`server/permits.rs` の `ask`](../crates/garenne/src/server/permits.rs#L31)、[`question.rs` の `permit`](../crates/garenne/src/question.rs#L471) | 質問・タスク | gh、質問記録 |
| 31 | 回答待ちを一覧にする | 人・メイン | asks | [`server/tasks.rs` の `asks`](../crates/garenne/src/server/tasks.rs#L403)、[`server/questions.rs` の `open_questions`](../crates/garenne/src/server/questions.rs#L210) | 質問・タスク | 質問・タスク記録 |
| 32 | 回答を登録して依頼者へ届ける | 人 | answer、画面 Answer、スマホ answer | [`server/tasks.rs` の `answer_on_screen`](../crates/garenne/src/server/tasks.rs#L533)、[`server/questions.rs` の `answer_question`](../crates/garenne/src/server/questions.rs#L153)、[`server/tasks.rs` の `task_act_as`](../crates/garenne/src/server/tasks.rs#L607) | 質問・タスク・記録 | 質問記録、通知 |
| 33 | 任せる範囲を変更する | 人 | scope accept | [`server/scope.rs` の `scope_op`](../crates/garenne/src/server/scope.rs#L14)、[`scope.rs` の `accept`](../crates/garenne/src/scope.rs#L475) | 質問・設定 | 設定、変更記録 |
| 34 | 人にレビューを依頼する | リード | request-review | [`server/requests.rs` の `request_review`](../crates/garenne/src/server/requests.rs#L7)、[`server/requests.rs` の `gather`](../crates/garenne/src/server/requests.rs#L48) | レビュー・質問・タスク | Git、質問記録 |
| 35 | 単発のレビューを実行する | 人・リード | review | [`review_cmd.rs` の `run`](../crates/garenne/src/review_cmd.rs#L40)、[`review.rs` の `ready`](../crates/garenne/src/review.rs#L558) | レビュー・設定 | Git、一時フォルダ、CLI |
| 36 | ワークフロー内でレビューする | サーバー | レビューステップ | [`server/steps.rs` の `review_step`](../crates/garenne/src/server/steps.rs#L515)、[`server/steps.rs` の `prepare_review`](../crates/garenne/src/server/steps.rs#L610)、[`review.rs` の `ready`](../crates/garenne/src/review.rs#L558) | レビュー・タスク・設定 | Git、CLI、実行ログ |
| 37 | 動作を確認して証拠を保存する | サーバー | 動作確認ステップ | [`server/steps.rs` の `verify_step`](../crates/garenne/src/server/steps.rs#L718)、[`server/steps.rs` の `prepare_verify`](../crates/garenne/src/server/steps.rs#L686)、[`verify.rs` の `receive`](../crates/garenne/src/verify.rs#L410) | レビュー・タスク | CLI、成果物 |
| 38 | 指摘の採否を登録する | リード | task flow judge | [`server/flows.rs` の `flow_act`](../crates/garenne/src/server/flows.rs#L6)、[`flow.rs` の `apply`](../crates/garenne/src/flow.rs#L614) | レビュー・タスク | タスク記録 |
| 39 | 通知を送信する | エージェント | notify | [`server.rs` の `handle_op`](../crates/garenne/src/server.rs#L689)、[`server/deliver.rs` の `answer`](../crates/garenne/src/server/deliver.rs#L195)、[`store.rs` の `notify`](../crates/garenne/src/store.rs#L178) | 記録・セッション | ソケット、通知記録 |
| 40 | 未読の通知を取得する | エージェント | inbox | [`server/deliver.rs` の `answer`](../crates/garenne/src/server/deliver.rs#L195)、[`store.rs` の `take_unread`](../crates/garenne/src/store.rs#L342) | 記録・セッション | 通知記録 |
| 41 | 前回読んだ後の変更を取得する | 人・メイン | since、画面 Unread | [`server/questions.rs` の `since_op`](../crates/garenne/src/server/questions.rs#L67)、[`server/questions.rs` の `slides`](../crates/garenne/src/server/questions.rs#L84) | 記録・チケット・タスク | 記録、既読位置 |
| 42 | 記録の互換性を比較する | 人 | records --compare | [`records.rs` の `ask`](../crates/garenne/src/records.rs#L357)、[`records.rs` の `compare_toward`](../crates/garenne/src/records.rs#L287) | 記録・設定 | 形式の JSON、旧版の実行ファイル |
| 43 | 重い処理の順番を予約する | リード・サブ | queue run | [`queue.rs` の `run`](../crates/garenne/src/queue.rs#L1208)、[`server/queue.rs` の `queue_run`](../crates/garenne/src/server/queue.rs#L395)、[`server/queue.rs` の `pump`](../crates/garenne/src/server/queue.rs#L196) | 資源・タスク | プロセス、キュー記録 |
| 44 | 別の Mac で処理を実行する | 人・リード | far run | [`far.rs` の `run`](../crates/garenne/src/far.rs#L516)、[`far_serve.rs` の `work`](../crates/garenne/src/far_serve.rs#L275) | 資源・設定 | SSH、Git、プロセス |
| 45 | 利用量を更新する | 定期 | watch_usage | [`server/usage.rs` の `watch_usage`](../crates/garenne/src/server/usage.rs#L12)、[`server/usage.rs` の `ask_usage`](../crates/garenne/src/server/usage.rs#L52) | 資源・セッション | Claude Code・Codex、利用量記録 |
| 46 | プロファイルを検査する | 人 | profile check | [`profile_cmd.rs` の `profile`](../crates/garenne/src/profile_cmd.rs#L12)、[`profile.rs` の `read_file`](../crates/garenne/src/profile.rs#L163) | 設定・セッション | TOML |
| 47 | 変更ファイルに適用する方針を表示する | 人・リード | policy show | [`policy_cmd.rs` の `policy`](../crates/garenne/src/policy_cmd.rs#L5)、[`policy.rs` の `load`](../crates/garenne/src/policy.rs#L548)、[`policy.rs` の `effect`](../crates/garenne/src/policy.rs#L490) | 設定・レビュー | Git、TOML |
| 48 | ロール別の skill を導入する | 人 | skill install、画面 SkillsInstall | [`report_cmd.rs` の `skill`](../crates/garenne/src/report_cmd.rs#L98)、[`server/screen_conn.rs` の `skills_op`](../crates/garenne/src/server/screen_conn.rs#L94)、[`skills.rs` の `install`](../crates/garenne/src/skills.rs#L261) | 設定・セッション | ファイル |
| 49 | スマホを登録する | 人 | 画面 PhonePair、スマホ pair | [`server/phone.rs` の `phone_op`](../crates/garenne/src/server/phone.rs#L172)、[`server/phone.rs` の `pair`](../crates/garenne/src/server/phone.rs#L561)、[`phone.rs` の `pair`](../crates/garenne/src/phone.rs#L281) | 端末・記録 | Tailscale、端末記録 |
| 50 | スマホからターミナルを操作する | 人 | スマホ operate | [`server/operate.rs` の `accept`](../crates/garenne/src/server/operate.rs#L103)、[`server/operate.rs` の `serve`](../crates/garenne/src/server/operate.rs#L537) | 端末・セッション | WebSocket、PTY |
| 51 | 回答待ち件数を送信する | 定期 | run_push | [`server/phone.rs` の `run_push`](../crates/garenne/src/server/phone.rs#L688)、[`server/phone.rs` の `push_once`](../crates/garenne/src/server/phone.rs#L821) | 端末・質問 | APNs、端末記録 |

### その他の操作

| 番号 | ドメイン | 目的 | 開始者と契機 | 主なファイルと関数 |
|---:|---|---|---|---|
| 52 | セッション | シェル連携を設定する | 人 shell-setup | [`wrap.rs` の `setup`](../crates/garenne/src/wrap.rs#L253) |
| 53 | セッション | シェルの登録を解除・再開する | ラッパー Release・Relaunch | [`server/adopt.rs` の `release`](../crates/garenne/src/server/adopt.rs#L204)、[`server/adopt.rs` の `relaunch`](../crates/garenne/src/server/adopt.rs#L241) |
| 54 | セッション | ターミナルに接続する | 人 attach | [`session_cmd.rs` の `attach_to`](../crates/garenne/src/session_cmd.rs#L305) |
| 55 | セッション | Codex の起動引数と hook を設定する | 人・hook codex args/session-start/hook | [`codex.rs` の `args`](../crates/garenne/src/codex.rs#L196)、[`codex_cmd.rs` の `codex_session_start`](../crates/garenne/src/codex_cmd.rs#L165) |
| 56 | セッション | 会話 ID とモデルを更新する | hook conversation/model | [`server/sessions.rs` の `sessions_op`](../crates/garenne/src/server/sessions.rs#L205) |
| 57 | セッション | ターンとサブエージェントの状態を記録する | hook turn/subagents | [`server/sessions.rs` の `sessions_op`](../crates/garenne/src/server/sessions.rs#L205)、[`server/deliver.rs` の `answer`](../crates/garenne/src/server/deliver.rs#L195) |
| 58 | セッション | PTY に状態を送信する | hook status | [`status.rs` の `send`](../crates/garenne/src/status.rs#L53) |
| 59 | セッション | Codex の待機列にメッセージを追加する | サーバー CodexQueue | [`server/codex_queue.rs` の `run_codex_queue`](../crates/garenne/src/server/codex_queue.rs#L90) |
| 60 | セッション | PTY 一覧と終了状態を同期する | サーバー watch_pty | [`server/pty.rs` の `settle_ended`](../crates/garenne/src/server/pty.rs#L105) |
| 61 | セッション | 残存プロセスを停止する | 定期 leftover | [`server/leftover.rs` の `sweep`](../crates/garenne/src/server/leftover.rs#L47) |
| 62 | セッション | 人の画面を奪うアプリを停止する | 定期 windows | [`server/windows.rs` の `watch_windows`](../crates/garenne/src/server/windows.rs#L60) |
| 63 | チケット | チケットと候補リードを照会する | メイン ticket list/show/leads、画面 Board | [`server/tickets.rs` の `leads`](../crates/garenne/src/server/tickets.rs#L874)、[`server/board.rs` の `board`](../crates/garenne/src/server/board.rs#L209) |
| 64 | チケット | 依頼を編集・取消する | 人・作成者 ticket edit/cancel | [`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275) |
| 65 | チケット | 選択を解除・並べ替えする | 人 ticket unpick、画面 TicketOrder | [`server/tickets.rs` の `ticket_op`](../crates/garenne/src/server/tickets.rs#L167) |
| 66 | チケット | クラウドへの送付・差し戻しを記録する | メイン ticket cloud | [`server/cloud.rs` の `record_sent`](../crates/garenne/src/server/cloud.rs#L121)、[`server/tickets.rs` の `change`](../crates/garenne/src/server/tickets.rs#L275) |
| 67 | チケット | 定期作業を表示・切替・即時実行する | 人 routine、画面 RoutineOn/Off | [`server/routines.rs` の `routine_op`](../crates/garenne/src/server/routines.rs#L307) |
| 68 | チケット | 短い名前を補完する | 定期 watch_names | [`server/naming.rs` の `name`](../crates/garenne/src/server/naming.rs#L71) |
| 69 | チケット | クラウドへ渡せる仕事を抽出する | 定期 watch_cloud | [`server/cloud.rs` の `watch_cloud`](../crates/garenne/src/server/cloud.rs#L141) |
| 70 | チケット | 終了タスクとチケットを照合する | サーバー settle_tickets | [`server/tickets.rs` の `settle_tickets`](../crates/garenne/src/server/tickets.rs#L955) |
| 71 | チケット | 取り消された PR を通知する | 定期 reverts | [`server/reverts.rs` の `watch`](../crates/garenne/src/server/reverts.rs#L18) |
| 72 | タスク | タスクを一覧・特定する | リード task list、Here | [`server/tasks.rs` の `task_op`](../crates/garenne/src/server/tasks.rs#L24) |
| 73 | タスク | PR の内容・順番・残り・取消を更新する | リード task pr write/stack/mark/drop/answer | [`server/tasks.rs` の `task_act`](../crates/garenne/src/server/tasks.rs#L193) |
| 74 | タスク | PR と修正の状態を再確認する | リード task refresh、定期 watch_tasks/watch_fixed | [`server/tasks.rs` の `refresh_prs`](../crates/garenne/src/server/tasks.rs#L117)、[`server/flows.rs` の `watch_fixed`](../crates/garenne/src/server/flows.rs#L555)、[`server/watch.rs` の `watch_tasks`](../crates/garenne/src/server/watch.rs#L119) |
| 75 | タスク | タスクを保留・解除する | リード task hold add/done | [`server/tasks.rs` の `task_act`](../crates/garenne/src/server/tasks.rs#L193) |
| 76 | タスク | ワークフローを再試行・停止する | リード task flow retry/stop | [`server/flows.rs` の `flow_act`](../crates/garenne/src/server/flows.rs#L6) |
| 77 | タスク | ログや証拠を取得する | リード task flow log/evidence、画面 TaskFile | [`task_cmd.rs` の `task_cmd`](../crates/garenne/src/task_cmd.rs#L11)、[`server/page.rs` の `task_file`](../crates/garenne/src/server/page.rs#L95) |
| 78 | タスク | 保留事項を人に提示・言語化する | メイン task raise/word | [`server/tasks.rs` の `task_act`](../crates/garenne/src/server/tasks.rs#L193) |
| 79 | タスク | 作業の完了・保持を指定する | リード task done/keep | [`server/tasks.rs` の `task_act`](../crates/garenne/src/server/tasks.rs#L193) |
| 80 | タスク | 決定を検索・表示する | 人 decision list/show | [`server/tasks.rs` の `decisions`](../crates/garenne/src/server/tasks.rs#L960) |
| 81 | タスク | 小さな指摘を issue に残す | サーバー nits | [`server/merge_steps.rs` の `nits_step`](../crates/garenne/src/server/merge_steps.rs#L318) |
| 82 | タスク | 起動時にタスクを復旧する | サーバー serve | [`server/tasks.rs` の `settle_tasks`](../crates/garenne/src/server/tasks.rs#L876)、[`server/flows.rs` の `kick_flow`](../crates/garenne/src/server/flows.rs#L249) |
| 83 | 質問 | 質問を撤回する | 質問者 ask --withdraw | [`server/questions.rs` の `question_op`](../crates/garenne/src/server/questions.rs#L117) |
| 84 | 質問 | 許可の照会と失効を処理する | 人 ask permit、定期 permits | [`server/permits.rs` の `show`](../crates/garenne/src/server/permits.rs#L89)、[`server/permits.rs` の `watch`](../crates/garenne/src/server/permits.rs#L205) |
| 85 | 質問 | 許可の聞き方を点検する | hook ask-stop | [`ask_stop.rs` の `hook`](../crates/garenne/src/ask_stop.rs#L215)、[`server/permits.rs` の `ask_rules`](../crates/garenne/src/server/permits.rs#L73) |
| 86 | 質問 | 任せる範囲を表示・変更通知する | 人 scope、サーバー | [`server/scope.rs` の `scope_op`](../crates/garenne/src/server/scope.rs#L14)、[`server/scope.rs` の `tell_changes`](../crates/garenne/src/server/scope.rs#L59) |
| 87 | 質問 | 未配達の回答を再送する | サーバー起動時 | [`server/questions.rs` の `tell_askers`](../crates/garenne/src/server/questions.rs#L182) |
| 88 | 記録 | 通知の購読・確認・既読管理をする | 人・hook inbox、画面 Peek/Recent | [`server/screen_conn.rs` の `follow`](../crates/garenne/src/server/screen_conn.rs#L6)、[`server/deliver.rs` の `answer`](../crates/garenne/src/server/deliver.rs#L195) |
| 89 | 記録 | 未読位置を変更する | 人 since、画面 UnreadRead/UnreadBack | [`server/questions.rs` の `slides`](../crates/garenne/src/server/questions.rs#L84)、[`since.rs` の `mark`](../crates/garenne/src/since.rs#L1035) |
| 90 | 記録 | 新しい仕事や報告でメインエージェントを起こす | サーバー wake | [`server/wake.rs` の `wake_desk`](../crates/garenne/src/server/wake.rs#L68)、[`server/wake.rs` の `wake_for_reports`](../crates/garenne/src/server/wake.rs#L253) |
| 91 | 記録 | 記録と残存物を点検する | 人 doctor | [`doctor.rs` の `run`](../crates/garenne/src/doctor.rs#L163) |
| 92 | 記録 | 期間別の実績を集計する | 人 stats | [`stats.rs` の `report`](../crates/garenne/src/stats.rs#L912) |
| 93 | 記録 | 記録の形式を出力する | 人 records | [`records.rs` の `shapes`](../crates/garenne/src/records.rs#L184) |
| 94 | 記録 | 定期 CI の失敗を通知する | 定期 runs | [`server/runs.rs` の `watch`](../crates/garenne/src/server/runs.rs#L25) |
| 95 | 記録 | 操作経路と活動時刻を記録する | サーバー 依頼時・定期 | [`server/calls.rs` の `record`](../crates/garenne/src/server/calls.rs#L42)、[`server/tasks.rs` の `keep_acted`](../crates/garenne/src/server/tasks.rs#L267) |
| 96 | 資源 | 待ち行列を表示・変更する | 人 queue、画面 QueueFirst/Withdraw/Stop | [`server/queue.rs` の `queue_act`](../crates/garenne/src/server/queue.rs#L286)、[`server/queue.rs` の `queue_view`](../crates/garenne/src/server/queue.rs#L359) |
| 97 | 資源 | 実行中の処理と送付先を追跡する | サーバー watch_running・QueueSent | [`server/queue.rs` の `watch_running`](../crates/garenne/src/server/queue.rs#L222)、[`server/queue.rs` の `queue_sent`](../crates/garenne/src/server/queue.rs#L524) |
| 98 | 資源 | 別の Mac との接続を確認する | 人 far check | [`far.rs` の `hello`](../crates/garenne/src/far.rs#L474) |
| 99 | 資源 | 負荷を記録・表示する | 人 load、画面 Monitor、定期 watch_load | [`server/load.rs` の `watch_load`](../crates/garenne/src/server/load.rs#L12)、[`server/queue.rs` の `monitor`](../crates/garenne/src/server/queue.rs#L347) |
| 100 | 資源 | ディスクの空きを測り古い生成物を削除する | 人 disk、定期 disk | [`disk.rs` の `measure`](../crates/garenne/src/disk.rs#L447)、[`server/disk.rs` の `tighten`](../crates/garenne/src/server/disk.rs#L33) |
| 101 | 資源 | 動作確認用フォルダを一覧・整理する | 人 trials、trials trim/sweep | [`report_cmd.rs` の `trials_cmd`](../crates/garenne/src/report_cmd.rs#L157) |
| 102 | 資源 | リードを追加できる空きを通知する | 定期 watch_room | [`server/room.rs` の `watch_room`](../crates/garenne/src/server/room.rs#L182) |
| 103 | 資源 | リードが待つ理由を記録する | 定期 watch_waits | [`server/waits.rs` の `watch_waits`](../crates/garenne/src/server/waits.rs#L60) |
| 104 | 設定 | 作業環境を一覧・検査する | 人 env list/check | [`env_cmd.rs` の `check_environments`](../crates/garenne/src/env_cmd.rs#L8)、[`server/sessions.rs` の `sessions_op`](../crates/garenne/src/server/sessions.rs#L205) |
| 105 | 設定 | 認証を検査する | 人 auth check | [`auth.rs` の `check`](../crates/garenne/src/auth.rs#L80) |
| 106 | 設定 | プロファイルを表示する | 人 profile show | [`profile_cmd.rs` の `profile`](../crates/garenne/src/profile_cmd.rs#L12) |
| 107 | 設定 | ワークフローを一覧・表示・検査する | 人 workflow list/show/check | [`workflow_cmd.rs` の `workflow`](../crates/garenne/src/workflow_cmd.rs#L5) |
| 108 | 設定 | 方針を検査する | 人 policy check | [`policy_cmd.rs` の `policy`](../crates/garenne/src/policy_cmd.rs#L5) |
| 109 | 設定 | skill を表示・生成・削除する | 人 skill、画面 Skills/SkillsRemove | [`report_cmd.rs` の `skill`](../crates/garenne/src/report_cmd.rs#L98)、[`server/screen_conn.rs` の `skills_op`](../crates/garenne/src/server/screen_conn.rs#L94) |
| 110 | 設定 | 外部設定の確認・整理・保留を記録する | 人 setup、定期 watch_setup | [`setup.rs` の `look`](../crates/garenne/src/setup.rs#L331)、[`server/phone.rs` の `watch_setup`](../crates/garenne/src/server/phone.rs#L738) |
| 111 | 端末 | スマホ連携を切り替え、登録と操作権を管理する | 人 画面 Phone 系 | [`server/phone.rs` の `phone_op`](../crates/garenne/src/server/phone.rs#L172) |
| 112 | 端末 | 質問・一覧・画像を取得する | 人 スマホ state/board/image | [`server/phone.rs` の `route`](../crates/garenne/src/server/phone.rs#L453) |
| 113 | 端末 | プッシュ通知先を登録する | 人 スマホ push | [`server/phone.rs` の `push_to_phone`](../crates/garenne/src/server/phone.rs#L640) |
| 114 | 端末 | 画面の接続先・版を確認して購読する | 画面 screen-socket、Hello/Describe/Subscribe | [`server/screen_conn.rs` の `screen_conn`](../crates/garenne/src/server/screen_conn.rs#L115) |
| 115 | 記録 | サーバーと通信サービスを起動・更新する | 人・CLI serve/mcp/pty-serve/restart-stale-core | [`main.rs` の `run`](../crates/garenne/src/main.rs#L1150)、[`server.rs` の `serve`](../crates/garenne/src/server.rs#L321)、[`mcp.rs` の `serve`](../crates/garenne/src/mcp.rs#L506) |
| 116 | 資源 | 実行プロセスを管理する | サーバー step-run、far serve/work | [`runner.rs` の `supervisor_main`](../crates/garenne/src/runner.rs#L228)、[`far_serve.rs` の `serve`](../crates/garenne/src/far_serve.rs#L36) |

### 操作を横断して読む例

**13 の開始と失敗時の処理**。決まりと保存先を分けるとき、次の順序が境界になる。

1. `server/tickets.rs:600–640` で渡せるチケットか、リードを追加できるかを確認し、タスク作成を頼む。既存のリードが引き取る 12 では `server/tickets.rs:537–578` から直接 make_task に進む。
2. `server/task_new.rs:50–103` で作業場所を用意してからセッションを起動し、リードとしてタスクに参加させる。参加までに失敗すると同ファイルの 116–129 行で起動済みセッションの停止とタスクの終了を試みる。
3. `server/tickets.rs:640–651` で初めてチケットの割当を保存する。ここで失敗するとタスクは既にある。再試行の設計では、起動前の失敗と区別する必要がある。

**32 の回答と再送**。画面とスマホは `server/tasks.rs:523–537` で質問 ID に応じて処理を選ぶ。
一般質問は `server/questions.rs:153–176` で権限と許可の有効性を調べ、回答内容を検査し、必要な許可を取り消してから回答を保存する。
その後に配達を試みる。届かなかったときは 87 で保存済みの回答を再送できる。タスク固有の回答は `task_act_as` に進むため、一般質問の保存方法をそのまま適用できない。

### インターフェースからの索引

各名前の後ろの数字は操作番号。範囲はその中の該当する操作を示す。
Rust の列挙型ごとに直下のバリアントを一つずつ数えた。引数の違いを足さず、内部用や非表示の項目も含めた。
CLI は `main.rs` と `ticket_cmd.rs`、`routine_cmd.rs`、`scope_cmd.rs` の clap 定義を照合した。

最上位は 49 種類。

| 列挙型 | 名前と操作番号 |
|---|---|
| `Cmd` | `mcp` 115、`serve` 115、`notify` 39、`inbox` 40/88、`codex` 55、`conversation` 56 |
| `Cmd` | `model` 56、`remind` 8、`ask-stop` 85、`subagents` 57、`turn` 57、`start` 1/2 |
| `Cmd` | `profile` 46/106、`env` 104、`auth` 105、`task` 17–23/28/38/72–79、`ticket` 9–15/63–66、`scope` 33/86 |
| `Cmd` | `routine` 16/67、`far` 44/98/116、`queue` 43/96、`since` 41/89、`stats` 92、`review` 35 |
| `Cmd` | `disk` 100、`trials` 101、`load` 99、`doctor` 91、`records` 42/93、`skill` 48/109 |
| `Cmd` | `setup` 110、`asks` 31、`ask` 29/30/83/84、`request-review` 34、`answer` 32、`decision` 27/80 |
| `Cmd` | `workflow` 107、`policy` 47/108、`sessions` 4、`role` 5、`stop` 7、`relaunch` 6 |
| `Cmd` | `screen-socket` 114、`attach` 54、`status` 58、`shell-setup` 52、`restart-stale-core` 115、`pty-serve` 115 |
| `Cmd` | `step-run` 116 |

| サブコマンドの親 | 定義された名前 |
|---|---|
| `skill` | `install`、`remove`、`build` |
| `setup` | `remove`、`done`、`keep`、`drop` |
| `far` | `check`、`run`、`serve`、`work` |
| `queue` | `run` |
| `auth` | `check` |
| `ask` | `permit` |
| `codex` | `args`、`session-start`、`hook` |
| `task` | `new`、`list`、`show`、`pr`、`flow`、`hold`、`refresh`、`done`、`raise`、`word`、`keep`、`clean` |
| `task flow` | `start`、`done`、`judge`、`retry`、`stop`、`log`、`evidence` |
| `decision` | `add`、`list`、`show` |
| `task hold` | `add`、`done` |
| `task pr` | `plan`、`mark`、`write`、`link`、`stack`、`drop`、`answer` |
| `workflow` | `list`、`show`、`check` |
| `profile` | `show`、`check` |
| `env` | `list`、`check` |
| `policy` | `show`、`check` |
| `trials` | `trim`、`sweep` |
| `ticket` | `add`、`list`、`show`、`edit`、`cloud`、`pick`、`unpick`、`leads`、`give`、`take`、`start`、`done`、`cancel` |
| `scope` | `accept` |
| `routine` | `on`、`off`、`run` |

**サーバー**。対象は `proto.rs` の `Op` 52 種類。`far::Op` や PTY の通信型は別系統。
`server.rs:608` の `handle_op` から操作別の関数へ進む。通知の既読などは `server/deliver.rs:195` も見る。
複合操作の内訳は別の列挙型で示し、52 に足さない。例えば `FlowProceed` と `FlowAllow` は `server/tasks.rs:180–181` で人の回答から選ぶ。

| 列挙型 | 名前と操作番号 |
|---|---|
| `Op` | `Notify` 39、`NotifyRole` 39、`NotifyUp` 39、`Inbox` 40、`Follow` 88、`Interrupted` 57 |
| `Op` | `HumanLine` 57、`RegisterCodex` 55、`Start` 1、`Environments` 104、`StartIn` 2、`TaskNew` 17 |
| `Op` | `Tasks` 72、`Task` 18、`Here` 72、`Ask` 29、`Remind` 8、`AskPermit` 30 |
| `Op` | `ShowPermits` 84、`RequestReview` 34、`Withdraw` 83、`Reply` 32、`Asks` 31、`Decide` 27 |
| `Op` | `Decisions` 80、`Ticket` 9–15/63–66、`Scope` 33/86、`AskRules` 85、`Routine` 16/67、`TaskAct` 19–23/28/32/38/73–79 |
| `Op` | `Sessions` 4、`Peek` 88、`TakeSummary` 88、`SummaryShown` 88、`Stop` 7、`Adopt` 3 |
| `Op` | `Relaunch` 53、`Conversation` 56、`Model` 56、`Since` 41/89、`Begun` 57、`Subagents` 57 |
| `Op` | `Release` 53、`RelaunchSession` 6、`SetRole` 5、`Ack` 88、`Shown` 88、`Given` 88 |
| `Op` | `QueueRun` 43、`QueueSent` 97、`Queue` 96、`ScreenSocket` 114 |
| `TaskAct` | `Plan` 19、`Link` 20、`Mark` 73、`Stack` 73、`Drop` 73、`Answer` 73 |
| `TaskAct` | `Reply` 32、`Words` 32、`WritePr` 73、`Keep` 79、`Refresh` 74、`Done` 79 |
| `TaskAct` | `Discard` 28、`LeftRaise` 78、`Word` 78、`Clean` 28、`FlowStart` 21、`FlowDone` 23 |
| `TaskAct` | `FlowJudge` 38、`FlowProceed` 32、`FlowAllow` 32、`FlowRetry` 76、`FlowStop` 76、`FlowRaise` 78 |
| `TaskAct` | `Hold` 75、`HoldDone` 75 |
| `TicketAct` | `Add` 9、`List` 63、`Edit` 64、`Pick` 10、`Unpick` 65、`Give` 11 |
| `TicketAct` | `Take` 12、`Start` 13、`Done` 15、`DoneByPr` 15、`Cancel` 64、`CloudPrompt` 14 |
| `TicketAct` | `CloudSent` 66、`CloudBack` 66、`Order` 65、`Leads` 63 |
| `RoutineAct` | `List` 67、`On` 67、`Off` 67、`Run` 67 |
| `ScopeAct` | `Show` 86、`Accept` 33 |
| `MarkAct` | `Read` 89、`Unread` 89、`Rows` 89、`ReadTo` 89、`UnreadFrom` 89 |

**画面**。`screen.rs` の `ScreenOp` 36 種類を `server/screen_conn.rs:166–263` と照合した。
`Start` は `Op::Start`、`Relaunch` は `Op::RelaunchSession` に変換するが、`Answer` は `answer_on_screen` に直接進む。

| 列挙型 | 名前と操作番号 |
|---|---|
| `ScreenOp` | `Describe` 114、`Hello` 114、`Subscribe` 114、`Start` 1、`Stop` 7、`Relaunch` 6 |
| `ScreenOp` | `SetRole` 5、`Peek` 88、`Recent` 88、`Answer` 32、`Board` 63、`Monitor` 99 |
| `ScreenOp` | `Unread` 41、`UnreadRead` 89、`UnreadBack` 89、`QueueFirst` 96、`QueueWithdraw` 96、`QueueStop` 96 |
| `ScreenOp` | `Task` 18、`TaskFile` 77、`TicketAdd` 9、`TicketPick` 10、`TicketUnpick` 65、`TicketOrder` 65 |
| `ScreenOp` | `TicketCancel` 64、`RoutineOn` 67、`RoutineOff` 67、`Phone` 111、`PhoneSwitch` 111、`PhonePair` 49 |
| `ScreenOp` | `PhoneUnpair` 111、`PhoneRemove` 111、`PhoneStage` 111、`Skills` 109、`SkillsInstall` 48、`SkillsRemove` 109 |

**スマホ**。`server/phone.rs:445–514` でメソッドとパスを一組として数えると 8 経路。

| HTTP | 操作 | HTTP | 操作 |
|---|---|---|---|
| POST `/api/pair` | 49 | GET `/api/state` | 112 |
| GET `/api/board` | 112 | POST `/api/pick` | 10 |
| GET `/api/image/{id}` | 112 | POST `/api/answer` | 32 |
| POST `/api/push` | 113 | GET `/api/operate` | 50 |

最後の経路は WebSocket に切り替える。`server/operate.rs` の `OperateIn` は `Proof`、`Touch`、`List`、`Open`、`Resize`、`Close`。端末への入力データは `typed` も参照。

**MCP**。`mcp.rs:230–366` の `tool` 登録 14 件を照合した。

| ツール | 操作 | ツール | 操作 |
|---|---|---|---|
| ask_human | 29 | ask_permission | 30 |
| notify_desk | 39 | read_inbox | 40・88 |
| show_task | 18 | plan_pr | 19・73 |
| show_ticket | 63 | list_tickets | 63 |
| add_ticket | 9 | finish_ticket | 15 |
| finish_step | 23 | list_environments | 104 |
| start_session | 2 | show_scope | 86 |

**サーバーの自動処理**。`server.rs:322–475` の起動箇所を基準に、定期、イベント待ち、起動時だけの復旧を分けた。設定で無効になる処理も含む。

| 契機 | 関数と操作番号 |
|---|---|
| 起動時の復旧 | settle_tasks 82、kick_flow 21・22、tell_askers 87、settle_tickets・tell_swept 70、tell_scope_reset・tell_changes 86 |
| 状態変化と通信 | CodexQueue::start 59、wake_desk・wake_for_reports 90、watch_pty 60、watch_running 97、run_phone 49・50・112、screen_conn 114 |
| タスクと PR | watch_fixed 74、keep_acted 95、watch_tasks 28・74、permits::watch 84、reverts::watch 71、runs::watch 94 |
| 配分と定期作業 | watch_routines 16、watch_usage 45、watch_load 99、watch_names 68、watch_room 102、watch_cloud 69、watch_waits 103 |
| 端末と保守 | run_push 51、watch_setup 110、windows::watch_windows 62、disk::watch 100、leftover::watch 61 |

`server/flows.rs:631–657` の内部動作も照合した。Ask は 22 で FlowEvent::Asked を記録し 31 の表示につながる。Tell は 39 の通知を使う。Agent・Script・Checks・Skip は 22、OpenPr は 24、Gate・DraftCi・Ready は 25、Merge は 26、Nits は 81、Review は 36、Verify は 37。内部動作を操作数に再加算していない。

## 4. モジュールを二つの軸で見る

`lib.rs` と `server.rs` のファイルを持つ直接の mod 宣言を各一行にした。前者の server 行は `server.rs` 自身だけを評価した。
ドメイン列は調査の起点となる主な関心事。複数のドメインに関係すること自体はレイヤーの混在に数えない。
各記号に続けて根拠となる型・関数を挙げた。二種類以上の責任を確認した行を「混ざっている」と数える。
例えば外部コマンドを呼ぶ関数を利用するだけなら U、直接コマンドを実行する処理まで書けば I も加える。入力形式への変換は F、業務上の選択条件は D とした。
テスト専用コードは除いた。単一の記号は他の責任がないという保証ではない。分類はコードを読んだ上での設計上の解釈である。

### lib.rs 直下（84 件のうち混ざっているもの 62 件）

| モジュール | ドメイン | レイヤーと根拠 | 対象 |
|---|---|---|---|
| [`access`](../crates/garenne/src/access.rs) | 質問 | D `Caller`・`notify`・`set_role` | 権限の判定 |
| [`adapter`](../crates/garenne/src/adapter.rs) | セッション | I `model_args`・`has_talk` | CLI 引数と会話ファイル |
| [`ask`](../crates/garenne/src/ask.rs) | 質問 | D `Ask`・`Answer`・`asks_with` | 回答待ちの抽出 |
| [`ask_stop`](../crates/garenne/src/ask_stop.rs) | 質問 | 混ざっている。D `judge`・`decide`、U `hook`、F `hook` | 許可の聞き方を検査 |
| [`ask_words`](../crates/garenne/src/ask_words.rs) | 質問 | D `stopped`・`Words` | 質問文の生成 |
| [`auth`](../crates/garenne/src/auth.rs) | セッション | 混ざっている。D `refusal`、I `ask_with` | 認証拒否の理由とコマンド |
| [`blob`](../crates/garenne/src/blob.rs) | 記録 | I `put`・`get` | 成果物の保存 |
| [`claude_tmp`](../crates/garenne/src/claude_tmp.rs) | 資源 | 混ざっている。U `tidy_in`、I `make` | 一時領域の整理と作成 |
| [`client`](../crates/garenne/src/client.rs) | セッション | 混ざっている。U `ensure_server`、I `send`・`spawn_server` | 起動の要否とソケット通信 |
| [`cloud`](../crates/garenne/src/cloud.rs) | チケット | 混ざっている。D `decide`、I `load` | 依頼先と上限設定 |
| [`codex`](../crates/garenne/src/codex.rs) | セッション | I `find_codex`・`hook_command` | Codex の探索と引数 |
| [`codex_gate`](../crates/garenne/src/codex_gate.rs) | セッション | 混ざっている。F `run`、I `quiet` | codex の代理実行 |
| [`command_needs`](../crates/garenne/src/command_needs.rs) | 資源 | D `needs_of` | 実行先に要ることの判定 |
| [`discard`](../crates/garenne/src/discard.rs) | 記録 | 混ざっている。D `fits`、I `work`・`file` | 削除対象の条件と削除 |
| [`disk`](../crates/garenne/src/disk.rs) | 資源 | 混ざっている。D `judge`、I `free`・`measure`、F `short_text` | 空き容量の評価・計測・表示 |
| [`doctor`](../crates/garenne/src/doctor.rs) | 記録 | 混ざっている。U `run`、I `entries`、F `print` | 残存物の点検と出力 |
| [`duties`](../crates/garenne/src/duties.rs) | セッション | 混ざっている。D `Duty`・`long`、I `keep` | ロールの説明と履歴 |
| [`environment`](../crates/garenne/src/environment.rs) | 設定 | 混ざっている。D `Environment`・`usable_id`、I `read_file` | 環境の定義と読込 |
| [`far`](../crates/garenne/src/far.rs) | 資源 | 混ざっている。D `has_secret`、U `run`、I `call`、F `finish` | 転送制限・SSH 依頼・終了処理 |
| [`far_serve`](../crates/garenne/src/far_serve.rs) | 資源 | 混ざっている。F `serve`、U `work`、I `launch` | リモート依頼とプロセス起動 |
| [`flow`](../crates/garenne/src/flow.rs) | タスク | D `Flow`・`apply`・`action` | 状態遷移と次の操作 |
| [`gate`](../crates/garenne/src/gate.rs) | タスク | D `judge`・`Verdict` | マージ前の判定 |
| [`git_drift`](../crates/garenne/src/git_drift.rs) | 設定 | 混ざっている。D `changed`、I `look` | 共用設定の比較と取得 |
| [`git_gate`](../crates/garenne/src/git_gate.rs) | 設定 | 混ざっている。D `writes`、F `gate` | Git 操作の制限と代理実行 |
| [`github`](../crates/garenne/src/github.rs) | タスク | I `gh`・`see`・`merge` | GitHub 操作 |
| [`leftover`](../crates/garenne/src/leftover.rs) | セッション | 混ざっている。D `pick`、I `look`・`stop` | 残存判定と停止 |
| [`load`](../crates/garenne/src/load.rs) | 資源 | 混ざっている。D `owner`、I `append`、F `report` | 負荷の帰属・記録・表示 |
| [`mcp`](../crates/garenne/src/mcp.rs) | セッション | 混ざっている。F `tools`・`serve`、U `call` | ツールの公開と要求先の選択 |
| [`merge`](../crates/garenne/src/merge.rs) | タスク | 混ざっている。D `parse`・`nits`、I `setting` | 設定の解釈と読込 |
| [`models`](../crates/garenne/src/models.rs) | 設定 | 混ざっている。D `is_family`、U `resolve`、I `list` | 系列の判別と製品別の一覧取得 |
| [`monitor`](../crates/garenne/src/monitor.rs) | 資源 | F `Monitor`・`make` | 画面用の負荷データ |
| [`naming`](../crates/garenne/src/naming.rs) | チケット | 混ざっている。D `fits`、I `run` | 短い名前の検査と CLI |
| [`operate`](../crates/garenne/src/operate.rs) | 端末 | 混ざっている。D `Stage`・`passed`、I `record` | 操作権と記録 |
| [`pace`](../crates/garenne/src/pace.rs) | 資源 | D `Pace`・`pace` | 消費速度の推計 |
| [`page`](../crates/garenne/src/page.rs) | タスク | F `TaskPage`・`runs` | 詳細画面への変換 |
| [`permission`](../crates/garenne/src/permission.rs) | 質問 | D `Form`・`missing` | 許可を求める条件 |
| [`permit`](../crates/garenne/src/permit.rs) | 質問 | D `Permit`・`unusual` | マージ許可の条件 |
| [`phone`](../crates/garenne/src/phone.rs) | 端末 | 混ざっている。D `Device`・`apply`、I `record`、F `PhoneView` | 端末状態・保存・画面 |
| [`pick`](../crates/garenne/src/pick.rs) | 設定 | D `Why`・`Pick` | 選択理由 |
| [`places`](../crates/garenne/src/places.rs) | 資源 | 混ざっている。D `choose`、I `facts_here` | 実行先の選択と環境調査 |
| [`policy`](../crates/garenne/src/policy.rs) | 設定 | 混ざっている。D `Policy`・`effect`、I `read_file` | 方針の適用と読込 |
| [`process`](../crates/garenne/src/process.rs) | セッション | I `running`・`process_start`・`stop` | OS のプロセス操作 |
| [`profile`](../crates/garenne/src/profile.rs) | 設定 | 混ざっている。D `Profile`・`candidates`、I `read_file` | 候補の選択と読込 |
| [`proto`](../crates/garenne/src/proto.rs) | セッション | 混ざっている。F `Op`・`Response`、D `needs_session` | 通信形式と送信元の制約 |
| [`push`](../crates/garenne/src/push.rs) | 端末 | 混ざっている。D `next`・`due`、I `post` | 通知条件・送信対象・APNs |
| [`question`](../crates/garenne/src/question.rs) | 質問 | 混ざっている。D `Question`・`check`、U `add`、I `record` | 回答の検査と質問の登録・保存 |
| [`queue`](../crates/garenne/src/queue.rs) | 資源 | 混ざっている。D `may_run`、U `run`、I `record`、F `print` | 順番の決定・実行・記録・表示 |
| [`recall`](../crates/garenne/src/recall.rs) | 質問 | D `by_answer`・`settled` | 許可の取り消し |
| [`records`](../crates/garenne/src/records.rs) | 記録 | 混ざっている。D `compare_toward`、U `ask`、I `shapes_of`、F `print` | 互換判定・旧版照会・表示 |
| [`request`](../crates/garenne/src/request.rs) | レビュー | 混ざっている。D `problems`・`checked`、I `locate` | 依頼条件と対象ファイルの照合 |
| [`review`](../crates/garenne/src/review.rs) | レビュー | 混ざっている。D `Finding`・`allowed`、U `gather`、I `change` | レビュー対象の選択と Git 差分 |
| [`review_cmd`](../crates/garenne/src/review_cmd.rs) | レビュー | 混ざっている。U `run`、I `run` | 単発レビューの進行とプロセス起動 |
| [`room`](../crates/garenne/src/room.rs) | 資源 | 混ざっている。D `judge`、I `mac`・`record` | 空きの判定と計測・記録 |
| [`routine`](../crates/garenne/src/routine.rs) | チケット | 混ざっている。D `Config`・`next_after`、I `read`・`record`、F `RoutineAct` | 実行予定・記録・操作 |
| [`runner`](../crates/garenne/src/runner.rs) | 資源 | 混ざっている。I `run`・`kill_group`、F `supervisor_main` | 子プロセスの管理と内部コマンド |
| [`runs`](../crates/garenne/src/runs.rs) | 記録 | 混ざっている。D `fresh`、I `load` | 通知対象の選択と設定 |
| [`scope`](../crates/garenne/src/scope.rs) | 質問 | 混ざっている。D `Table`・`level`、U `accept`、I `write`、F `ScopeAct` | 任せる範囲の決定・保存・操作 |
| [`screen`](../crates/garenne/src/screen.rs) | 端末 | F `ScreenOp`・`Snapshot`・`schema` | 画面の通信形式 |
| [`server`](../crates/garenne/src/server.rs) | セッション | 混ざっている。F `handle_op`、U `serve`、I `bind_private` | 要求の振り分け・復旧・待受 |
| [`session`](../crates/garenne/src/session.rs) | セッション | 混ざっている。D `SessionRec`・`renewed`、I `load`・`argv` | セッションの状態と記録・CLI 引数 |
| [`setup`](../crates/garenne/src/setup.rs) | 設定 | 混ざっている。D `Feature`、U `refresh`、I `read`、F `list` | 設定の追跡と一覧表示 |
| [`since`](../crates/garenne/src/since.rs) | 記録 | 混ざっている。D `fold`、U `mark`、I `save`、F `print` | 既読の集約・更新・表示 |
| [`skill_pack`](../crates/garenne/src/skill_pack.rs) | 設定 | I `Pack`・`write` | エージェント向け配布形式 |
| [`skills`](../crates/garenne/src/skills.rs) | 設定 | 混ざっている。D `for_all`、U `install`、I `copy` | 対象ロールとファイル配置 |
| [`skills_view`](../crates/garenne/src/skills_view.rs) | 設定 | 混ざっている。F `SkillsView`、U `view` | 導入状況の照会と表示 |
| [`spare`](../crates/garenne/src/spare.rs) | 資源 | D `Spare`・`judge` | 余る利用枠の判定 |
| [`spent`](../crates/garenne/src/spent.rs) | レビュー | I `read` | CLI 出力の解釈 |
| [`split`](../crates/garenne/src/split.rs) | 資源 | D `choose`・`better` | 候補間の配分 |
| [`stats`](../crates/garenne/src/stats.rs) | 記録 | 混ざっている。D `period`、U `report`、I `load`、F `print` | 期間集計・取得・表示 |
| [`status`](../crates/garenne/src/status.rs) | セッション | 混ざっている。F `status`、I `send` | hook の状態と PTY 通信 |
| [`store`](../crates/garenne/src/store.rs) | 記録 | 混ざっている。D `wakes`、I `append_json`・`read_repaired` | 起動条件と JSONL |
| [`subagents`](../crates/garenne/src/subagents.rs) | セッション | 混ざっている。D `Subagent`・`apply`、I `write` | サブエージェントの状態と保存 |
| [`tailscale`](../crates/garenne/src/tailscale.rs) | 端末 | 混ざっている。D `admits`、I `whois` | 接続許可とノードの照会 |
| [`target`](../crates/garenne/src/target.rs) | 資源 | 混ざっている。U `sweep`、I `entries` | ビルド結果の整理 |
| [`task`](../crates/garenne/src/task.rs) | タスク | 混ざっている。D `TaskRec`・`blockers`、U `create`、I `write` | タスクの制約と作成・保存 |
| [`terms`](../crates/garenne/src/terms.rs) | 質問 | 混ざっている。U `check`、I `ask` | 質問文の点検と外部コマンド |
| [`ticket`](../crates/garenne/src/ticket.rs) | チケット | 混ざっている。D `Ticket`・`fate`・`allowed`、I `write` | 状態の条件と追記 |
| [`trial`](../crates/garenne/src/trial.rs) | 資源 | 混ざっている。U `trim_in`、I `read` | 動作確認用の場所の整理 |
| [`usage`](../crates/garenne/src/usage.rs) | 資源 | 混ざっている。D `UsageWindow`・`spent`、I `read` | 利用量の集計と取得 |
| [`verify`](../crates/garenne/src/verify.rs) | レビュー | 混ざっている。D `verdict`、U `plan`、I `argv`・`write_evidence` | 結果判定・計画・CLI と証拠 |
| [`waits`](../crates/garenne/src/waits.rs) | 資源 | 混ざっている。D `On`・`last_ends`、I `record` | 待ち理由と履歴 |
| [`windows`](../crates/garenne/src/windows.rs) | セッション | 混ざっている。D `judge_open`、I `write_gates`、F `gate` | 表示の制限と代理コマンド |
| [`workflow`](../crates/garenne/src/workflow.rs) | タスク | 混ざっている。D `Workflow`・`check_flow`、I `read_file` | 定義の整合性と読込 |
| [`worktree`](../crates/garenne/src/worktree.rs) | タスク | 混ざっている。D `reusable`、I `git`・`prepare_slot` | 再利用の条件と Git 操作 |
| [`wrap`](../crates/garenne/src/wrap.rs) | セッション | 混ざっている。F `run`、U `adopt`、I `launch` | シェル連携と起動 |

### server/ 配下（42 件のうち混ざっているもの 35 件）

| モジュール | ドメイン | レイヤーと根拠 | 対象 |
|---|---|---|---|
| [`adopt`](../crates/garenne/src/server/adopt.rs) | セッション | 混ざっている。F `adopt`、U `relaunch`・`release` | シェルからの要求と再開 |
| [`board`](../crates/garenne/src/server/board.rs) | チケット | 混ざっている。U `board`、F `ticket_view` | 一覧の集約と表示 |
| [`calls`](../crates/garenne/src/server/calls.rs) | 記録 | 混ざっている。F `new`、I `record` | 操作名の変換と記録 |
| [`cleanup`](../crates/garenne/src/server/cleanup.rs) | タスク | 混ざっている。U `clean_task`、D `settle_digest` | 片付けと残存物の識別 |
| [`cloud`](../crates/garenne/src/server/cloud.rs) | チケット | U `ask_cloud`・`watch_cloud` | クラウド依頼の進行 |
| [`codex_queue`](../crates/garenne/src/server/codex_queue.rs) | セッション | I `run_codex_queue` | Codex への配達 |
| [`deliver`](../crates/garenne/src/server/deliver.rs) | 記録 | 混ざっている。F `answer`、U `up_of` | 通信要求と宛先の決定 |
| [`disk`](../crates/garenne/src/server/disk.rs) | 資源 | U `tighten`・`after_step` | 空きに応じた整理 |
| [`flows`](../crates/garenne/src/server/flows.rs) | タスク | 混ざっている。F `flow_act`、U `kick_flow`・`flow_step` | 操作の解釈と進行 |
| [`gate_steps`](../crates/garenne/src/server/gate_steps.rs) | タスク | 混ざっている。U `open_pr_step`・`gate_step`、I `ms` | 提出・判定と待ち時間設定 |
| [`leftover`](../crates/garenne/src/server/leftover.rs) | セッション | 混ざっている。U `sweep`、I `holder` | 残存物の確認と PTY 通信 |
| [`load`](../crates/garenne/src/server/load.rs) | 資源 | 混ざっている。U `watch_load`、I `processes` | 負荷の定期取得とプロセス調査 |
| [`merge_steps`](../crates/garenne/src/server/merge_steps.rs) | タスク | 混ざっている。D `ready`、U `merge_step` | マージ条件と実行 |
| [`naming`](../crates/garenne/src/server/naming.rs) | チケット | 混ざっている。U `watch_names`、I `name` | 命名の再試行と記録 |
| [`operate`](../crates/garenne/src/server/operate.rs) | 端末 | 混ざっている。F `OperateIn`、U `serve`、I `open` | 操作要求・接続管理・通信 |
| [`page`](../crates/garenne/src/server/page.rs) | タスク | 混ざっている。U `task_page`、F `decision` | 詳細の取得と画面用変換 |
| [`permits`](../crates/garenne/src/server/permits.rs) | 質問 | 混ざっている。U `fresh`・`watch`、D `expired` | 許可の再確認と期限判定 |
| [`phone`](../crates/garenne/src/server/phone.rs) | 端末 | 混ざっている。F `route`、U `phone_op`・`run_push`、I `listen` | HTTP・端末操作・待受 |
| [`pty`](../crates/garenne/src/server/pty.rs) | セッション | 混ざっている。I `pty_request`、U `settle_ended` | PTY 通信と終了処理 |
| [`questions`](../crates/garenne/src/server/questions.rs) | 質問 | 混ざっている。F `question_op`、U `answer_question`・`tell_askers` | 要求の解釈と回答の配達 |
| [`queue`](../crates/garenne/src/server/queue.rs) | 資源 | 混ざっている。F `queue_run`、U `pump`・`step_turn` | 依頼の受付と順番管理 |
| [`relaunch`](../crates/garenne/src/server/relaunch.rs) | セッション | 混ざっている。U `relaunch_session`、D `resumable`、I `resumable` | 再起動と再開条件 |
| [`remind`](../crates/garenne/src/server/remind.rs) | セッション | U `remind` | ロールと作業の再提示 |
| [`requests`](../crates/garenne/src/server/requests.rs) | レビュー | U `request_review`・`gather` | 人への依頼に必要な情報の収集 |
| [`reverts`](../crates/garenne/src/server/reverts.rs) | チケット | 混ざっている。D `undoes`、U `watch`、I `look` | 取消判定・追跡・保存 |
| [`roles`](../crates/garenne/src/server/roles.rs) | セッション | U `set_role`・`review_switch` | ロールの変更 |
| [`room`](../crates/garenne/src/server/room.rs) | 資源 | 混ざっている。U `check_room`、I `room_poll_interval` | 空きの確認と監視頻度の取得 |
| [`routines`](../crates/garenne/src/server/routines.rs) | チケット | 混ざっている。F `routine_op`、U `tick`・`write_ticket` | 定期作業の操作と発行 |
| [`runs`](../crates/garenne/src/server/runs.rs) | 記録 | 混ざっている。U `watch`、I `write` | 定期 CI の確認と保存 |
| [`scope`](../crates/garenne/src/server/scope.rs) | 質問 | 混ざっている。F `scope_op`、U `tell_changes` | 範囲の変更と通知 |
| [`screen_conn`](../crates/garenne/src/server/screen_conn.rs) | 端末 | 混ざっている。F `screen_conn`、U `skills_op` | 画面要求と導入処理 |
| [`sessions`](../crates/garenne/src/server/sessions.rs) | セッション | 混ざっている。F `sessions_op`、U `stop` | セッション操作の解釈と停止 |
| [`start`](../crates/garenne/src/server/start.rs) | セッション | 混ざっている。F `start_in`、U `start`・`check_lead_model` | 環境指定・起動・モデル制約 |
| [`steps`](../crates/garenne/src/server/steps.rs) | レビュー | 混ざっている。U `review_step`・`verify_step`、I `command` | レビューと動作確認の実行管理 |
| [`task_new`](../crates/garenne/src/server/task_new.rs) | タスク | 混ざっている。F `task_new_asked`、U `make_task` | 作成依頼と作業場所の準備 |
| [`tasks`](../crates/garenne/src/server/tasks.rs) | タスク | 混ざっている。F `task_op`、U `task_act`・`refresh_prs` | 依頼の解釈と PR の更新 |
| [`tickets`](../crates/garenne/src/server/tickets.rs) | チケット | 混ざっている。F `ticket_op`、U `change`、D `check_seen` | 操作の解釈・更新・状態の照合 |
| [`usage`](../crates/garenne/src/server/usage.rs) | 資源 | 混ざっている。U `watch_usage`、I `ask_usage` | 利用量の定期取得と保存 |
| [`waits`](../crates/garenne/src/server/waits.rs) | 資源 | 混ざっている。U `watch_waits`、I `keep_file` | 待ち理由の追跡と保存 |
| [`wake`](../crates/garenne/src/server/wake.rs) | 記録 | 混ざっている。U `try_wake`、F `text` | 通知先の起動と文面 |
| [`watch`](../crates/garenne/src/server/watch.rs) | タスク | 混ざっている。U `watch_tasks`、I `poll_interval` | PR の追跡と監視頻度の取得 |
| [`windows`](../crates/garenne/src/server/windows.rs) | セッション | U `watch_windows`・`roots` | 表示制限の適用 |

## 5. 依存の決まりから外れる所と、変更が複数箇所に及ぶ所

以下は**確認した例の件数**。全違反の推定値ではない。テストを除き、a は判断と外側の依存の組、b は外部操作に含まれる独立した決まり、c は複数経路に分かれた共通の目的、d は初期化が複数ある型を各 1 件とした。
c と d は調査の候補であり、複数箇所にあるだけで不具合とはいえない。観点をまたぐ同じ行もあるので合計しない。

### a. 判断から外側への参照（8 件）

| ID | ファイル:行 | 根拠 |
|---|---|---|
| A1 | access.rs:34,424–425、proto.rs:25 | 送信者の必要性を決める notify が通信型 Kind の needs_session に依存する |
| A2 | gate.rs:5,92,113–115 | judge は gh の結果を表す Seen と Check に加え github::stamp を使う。ネットワーク呼び出しはなく、型と時刻表現への依存 |
| A3 | permit.rs:11,17,49 | マージ許可の例外判定 unusual の入力 Facts が GitHub 側の Seen に結び付く |
| A4 | question.rs:403–406 | 質問の背景と詳細の長さの制約が通信側の proto::MAX_BODY に直結する |
| A5 | task.rs:1092–1097 | 同じ残存物を再度扱う条件で store::now_ms を読む |
| A6 | queue.rs:703–709 | next_ready が次の実行候補を選ぶ途中で現在時刻を取得する |
| A7 | server/permits.rs:147–148 | expired は期限との比較の中で時計を読む。時刻を引数にすれば境界値を固定できる |
| A8 | server/relaunch.rs の `resumable` | 再開可否の判定中にフォルダの存在、プロセス一覧、起動引数を調べる |

### b. インフラ側にある決まり（5 件）

| ID | ファイル:行 | 根拠 |
|---|---|---|
| B1 | store.rs:120–121,224、server/deliver.rs:233 | 通知の保存側が、送信者と種類に応じてメインエージェントを起こす条件を定める |
| B2 | worktree.rs:587–600 | Git の情報を読む処理が、同じリポジトリ・最上位・変更なし・操作中でないという再利用条件も決める |
| B3 | discard.rs:117–137 | 削除対象の種類別に、ジョブ ID や作業用フォルダの許容名を定める。削除直前の再確認は維持する必要がある |
| B4 | tailscale.rs:131 | 接続元の取得と同じモジュールで、自分自身からのアクセスを拒否する |
| B5 | request.rs:135–152 | ファイルの存在と Git の内容を取得しつつ、変更対象なら消えたパスを許す、バイナリなら行指定を求めないという条件も決める |

### c. 同じ目的の手順が分かれる所（5 件）

| ID | 経路とファイル:行 | 共通部分と違い |
|---|---|---|
| C1 | 対話セッションの開始。server/start.rs の `start_in`・`ready`、server/adopt.rs、server/relaunch.rs の `prepare`・`again`、wrap.rs | サーバーが新しく始めるときと再開するときの引数と環境は、start.rs の `ready` に取り出した。シェル経由では、引数を server/adopt.rs が、環境を wrap.rs が作り、ラッパーが起動する。予約を解く手順は server/sessions.rs の `release_id`、メインエージェントの役を戻さない条件は session.rs の `keep_desk` に取り出した。再開だけは元の ID と会話を引き継ぐ |
| C2 | 非対話レビュー。review_cmd.rs:40、server/steps.rs:500,545,595 | 材料とモデルの用意・引数・答えの記録は、review.rs の ready・hand・record に取り出した。残る違いは、実行のしかた。単発は直接 spawn、ワークフローは同ファイルの command（141）から runner::run を使う |
| C3 | 質問への回答。ask_cmd.rs の `Cmd::Answer`、server/screen_conn.rs、server/phone.rs、server/tasks.rs の `answer_on_screen`、server/questions.rs の `question_op` | 質問の ID の見分け方は、ask.rs の `of` に取り出した。CLI は、一般の質問とタスクの中のことを別々の依頼でサーバーに渡す。スマホも画面と同じ関数を使う。権限の根拠は経路ごとに異なる |
| C4 | チケットの作成。server/tickets.rs:300–340、server/routines.rs:265–305、ticket.rs:1289–1297 | 通常依頼と定期作業が作成元や初期状態を設定し、ともに Tickets::add を呼ぶ。定期作業には有効化時の同意がある |
| C5 | 処理の順番待ち。server/queue.rs:395–452,581–610 | CLI とワークフローで別々に実行条件を用意する。後者はこの Mac に限定し、依頼元プロセスを持たない |

**起動についての補足**。報告にあった 6 ファイルのうち、対話用は C1、レビュー用は C2 に分かれる。
動作確認では `verify.rs:139,250,265` が計画・実行者・引数を用意し、`server/steps.rs:680–695,774` が実行を依頼する。
`server/steps.rs:263–276` の `agent_step` は既存セッションに順番を通知して完了を待つ。
`verify.rs` を独立したプロセス起動箇所としては数えなかった。対話用の再開と非対話の証拠保存を一つの操作にまとめる理由も弱い。

### d. 同じ型の初期化が複数ある所（4 型）

対象は C1・C4・C5 のデータ。構造体リテラルを検索し、テスト、型の定義、分解、表示用コピー、状態の更新だけの式を除き、開始・再開・登録に渡す式を数えた。

| ID | 型 | 箇所数 | ファイル:行と確認点 |
|---|---|---:|---|
| D1 | SessionRec | 3 | server/start.rs、server/adopt.rs、server/relaunch.rs。新規 2、再開 1。いずれも started に渡す。共通の初期値は、session.rs の `new`（新規）と `again`（再開）に取り出した |
| D2 | session::Launch | 2 | 起動時と再開時に CLI の引数を用意していた。server/start.rs の `ready` の 1 か所に取り出した |
| D3 | Ticket | 2 | server/tickets.rs、server/routines.rs。共通の初期値は、ticket.rs の `new` に取り出した |
| D4 | queue::Job | 2 | server/queue.rs の 2 か所。共通の初期値は、queue.rs の `new` に取り出した |

「SessionRec が 4 か所」という数は、上記 3 ファイルで `SessionRec {` を検索すれば再現する。
`server/relaunch.rs:258` は稼働確認のためだけに stopped を変えた一時コピーだった。別に `server/sessions.rs:134,147` には表示用のコピーがある。
検索の一致数を新規登録の数とみなすと、表示や確認のための更新まで一緒に変更しかねない。

## 6. 目標の形の候補（仮説）

同じ操作 13 の変更でどこを読むか、操作 32 で CLI と端末の間に同じ判断を書かずに済むか、という二点で比べる。以下は配置例で、既存ファイルを丸ごと移す前提は置かない。

| 観点 | レイヤーを外側にする | ドメインを外側にする |
|---|---|---|
| 配置例 | `domain/ticket/`、`usecase/ticket/start.rs`、`infra/ticket/`、`interface/cli/` | `ticket/domain/`、`ticket/usecase/start.rs`、`ticket/infra/`、`ticket/interface/` |
| チケットの開始 | 権限・空きの判断と I/O の違いが分かりやすい。1 操作を追うと複数の最上位フォルダを行き来する | Ticket の変更、記録、操作を近くに置ける。開始時に task と session を相互に呼ぶと循環しやすい |
| 回答の共有 | CLI と画面の変換を F に置き、質問の振り分けを U に集めやすい。U が巨大になれば検索が難しい | 質問の失効と回答を近くに置ける。タスク固有の回答と共通の端末 API の置き場所を決める必要がある |
| 変更を検査する方法 | D の依存先を Cargo で制限しやすい。全ドメインを一つの D に置くと一変更で広く再ビルドする | チケットだけの変更を追いやすい。各ドメイン内で同じ JSONL 処理を増やさない共通契約が必要 |

### クレート境界の候補

- **判定だけを共有する候補**。gate と permit が使う PR・CI の事実を小さな値型にし、GitHub 側で変換する。A2・A3 を解消できるかが条件。Flow 全体を渡し続けると review や workflow への参照も残る。
- **記録の読み書きを共有する候補**。store の JSONL 追記・修復読込と records の形式比較を別々に評価する。通知の起動条件 B1 や、全形式を集める `records::shapes` を低い層に持ち込むと循環しやすい。
- **セッションの値と選択条件を共有する候補**。Agent・Role と、外部の状態を引数で受ける選択処理だけを候補にする。PTY、CLI 探索、保存を含む session 全体の移動では adapter との相互参照が残る。

#318 の集計では session の参照元は 42、server の参照先は 74。テストを含む文字列集計なので、これだけでは再ビルド範囲は決まらない。
Cargo では依存先と入力が変わらずキャッシュが有効なクレートを再利用できる。一方で共通型の変更は依存元に及び、リンクや Nix のキャッシュ条件にも左右される。
候補ごとに、画面だけを変更した場合と共有型を変更した場合で、同じキャッシュ条件のビルド時間と再コンパイルしたクレート数を比べたい。短縮時間は未測定。

## 7. 最初の一歩

各案は 1 PR を想定する。ファイル数は同じファイル内に単体テストを置く想定。削減数は上の ID が成立しなくなる場合だけを数えた。いずれも通信形式、保存形式、権限、操作順を維持する案。

| 候補 | 変更見込み | 確認すること | 減る見込み |
|---|---|---|---|
| 許可の期限比較に現在時刻を渡す | 1 ファイル、server/permits.rs | expired の各呼び出しで従来と同じ時点に時計を読む。期限なし・直前・一致・直後を比較し、GitHub 照会後も再取得する | A7 の 1 件 |
| 待機前の Job の初期化を一つにする | 1 ファイル、server/queue.rs | CLI とステップで異なる proc、wish、queued_ms などは引数に残す。共通の開始前の値を一つの式にする | D4 の 1 件。実行経路 C5 は残る |
| Ticket の作成時の既定値を一つにする | 3 ファイル、ticket.rs、server/tickets.rs、server/routines.rs | 通常依頼と定期作業で異なる state、routine、by、spare を明示して渡し、保存前後の値を比較する | D3 の 1 件。作成元の違い C4 は残る |

どの配置やクレートを採用するかは未決定。三案とも先にフォルダ構成を決めずに着手できる。
