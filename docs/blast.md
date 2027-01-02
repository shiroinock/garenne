# ファイルごとの最悪の段(下書き)

そのファイルの処理を間違えたら、最悪どこまで影響が及ぶかを表にした。人が段と理由を確かめるための下書きで、マージの判断にはまだ使わない。

| 段 | 最悪の影響 |
|---|---|
| 1 | テストや文書に誤りが残る。アプリを使う人には何も起きない。 |
| 2 | 動かなくなるか、表示が崩れる。前の版に戻せば直る。 |
| 3 | 記録や作業中の変更が消えるか、進行中の仕事が止まる。前の版に戻しても、失った分は戻らない。 |
| 4 | 情報が外に出る、人が許可した範囲を越えて操作できる、またはビルドの手順や配布物が変わる。 |

今のコードから呼び出す処理も含め、複数の段に当たるときは一番高い段を取る。たとえば同じ Mac の画面でも、進み具合を描くだけなら段 2、チケットを取り消せるなら段 3、人に代わって承認を送れるなら段 4 とした。

「リポジトリ全体」と「端末と PTY」はリポジトリの先頭から、ほかの表は見出しのフォルダからのパス。テストなど、同じ段のファイルをまとめた行の `*` は `/` をまたがない。新しいファイルの段は、その処理を見て決める。

## リポジトリ全体

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 1 | `LICENSE`・`README.md`・`app/ThirdParty/ghostty/LICENSE`・`docs/SECURITY.md`・`docs/blast.md`・`docs/setup/far.md`・`docs/setup/push.md`・`docs/swiftui.md`・`docs/verify/app.md`・`docs/verify/core.md`・`docs/verify/ios.md` | 説明やライセンスの記載を誤る |
| 1 | `crates/*/tests/*`・`crates/garenne/tests/core/*.rs`・`app/Tests/*/*.swift`・`ios/Kit/Tests/*/*.swift`・`ios/Terminal/Tests/*.swift`・`spec/*.qnt`・`spec/*.als`・`spec/README.md`・`mods/garenne-claude/hooks/register.test.ts` | テストや設計モデルが誤りを見逃す |
| 1 | `rustfmt.toml` | 書式が変わる |
| 4 | `.gitignore` | 公開したくないファイルまでコミットの候補になる |
| 4 | `AGENTS.md`・`CLAUDE.md`・`.garenne/policy.toml`・`mods/skills/*/SKILL.md` | エージェントに許可する操作やレビューの条件が変わる |
| 4 | `Cargo.toml`・`Cargo.lock`・`crates/*/Cargo.toml`・`flake.nix`・`flake.lock`・`renovate.json`・`spec/check.sh`・`licenses/*`・`.github/nix-cache.pub`・`.github/workflows/*.yml` | ビルドに使う依存や検査の手順が変わる |
| 4 | `crates/garenne/agents/claude.toml`・`crates/garenne/agents/codex.toml`・`crates/garenne/routines/deps-update.toml`・`crates/garenne/routines/fast-checks.toml`・`crates/garenne/routines/speed-up.toml`・`crates/garenne/workflows/change.toml`・`mods/garenne-claude/.claude-plugin/plugin.json`・`mods/garenne-claude/.mcp.json`・`mods/garenne-claude/hooks/hooks.json`・`mods/garenne-claude/hooks/register.ts`・`mods/garenne-claude/tsconfig.json` | エージェントの起動や実行するコマンドが変わる |
| 3 | `crates/garenne/profiles/pace.toml` | モデルを選べず仕事が止まる |
| 3 | `schema/records.json`・`schema/revisions.txt`・`schema/screen.json` | 保存した記録や画面からの依頼が読めなくなる |
| 4 | `schema/mcp.json`・`schema/phone.json` | 外部とのやり取りや操作の範囲が変わる |

## `crates/garenne/src/`

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 2 | `ask_words.rs`・`monitor.rs`・`page.rs`・`spent.rs` | 質問の文や進み具合、集計の表示を誤る |
| 2 | `env_cmd.rs`・`profile_cmd.rs`・`workflow_cmd.rs` | 設定や定義のファイルの検査と表示を誤る |
| 3 | `ask.rs`・`inbox_cmd.rs`・`question.rs`・`request.rs`・`waits.rs` | 質問やレビュー依頼が消え、返事を待ったままになる |
| 3 | `blob.rs`・`decision_cmd.rs`・`doctor.rs`・`load.rs`・`records.rs`・`since.rs`・`since_cmd.rs`・`stats.rs`・`store.rs`・`task.rs`・`ticket.rs` | 成果物や記録が壊れ、再開できなくなる |
| 3 | `disk.rs`・`flow.rs`・`pace.rs`・`pick.rs`・`profile.rs`・`queue.rs`・`room.rs`・`spare.rs`・`split.rs`・`status.rs` | 実行順や空きの判断を誤り、仕事が止まる |
| 3 | `claude_tmp.rs`・`discard.rs`・`leftover.rs`・`process.rs`・`trial.rs`・`worktree.rs` | 作業中のファイルを消すか、動いているプロセスを止める |
| 3 | `setup.rs` | 設定やその記録を消す |
| 4 | `lib.rs` | 一時ファイルをほかの利用者が読める |
| 3 | `screen.rs`・`screen/swift.rs`・`subagents.rs` | セッションの状態や画面からの操作を取り違える |
| 4 | `windows.rs`・`windows/garenne-headless.cjs` | エージェントに許していない操作が通る |
| 4 | `access.rs`・`ask_cmd.rs`・`ask_stop.rs`・`auth.rs`・`auth_cmd.rs`・`codex_gate.rs`・`git_drift.rs`・`git_gate.rs`・`permission.rs`・`scope.rs`・`scope_cmd.rs` | 依頼元や人の返事を取り違え、許可していない操作を通す |
| 4 | `gate.rs`・`merge.rs`・`permit.rs`・`policy.rs`・`recall.rs` | 承認や検査が足りないままマージできる |
| 4 | `cloud.rs`・`far.rs`・`far_cmd.rs`・`far_serve.rs`・`github.rs`・`naming.rs`・`operate.rs`・`phone.rs`・`places.rs`・`policy_cmd.rs`・`push.rs`・`review.rs`・`review_cmd.rs`・`runs.rs`・`tailscale.rs`・`usage.rs` | 外部サービスや別の端末に作業内容が渡る |
| 4 | `adapter.rs`・`codex.rs`・`codex_cmd.rs`・`duties.rs`・`mcp.rs`・`report_cmd.rs`・`skill_pack.rs`・`skill_pack/claude.rs`・`skills.rs`・`wrap.rs` | エージェントに渡す指示や使える道具が変わる |
| 4 | `command_needs.rs`・`queue_cmd.rs`・`restart_stale_core_cmd.rs`・`routine.rs`・`routine_cmd.rs`・`runner.rs`・`session.rs`・`session_cmd.rs`・`shell_setup_cmd.rs`・`target.rs`・`verify.rs`・`workflow.rs` | 実行するコマンドやビルド先が変わる |
| 4 | `client.rs`・`main.rs`・`proto.rs`・`server.rs`・`task_cmd.rs`・`task_request.rs`・`text_arg.rs`・`ticket_cmd.rs` | サーバーへの依頼や設定を通じて許可の範囲が変わる |

## `crates/garenne/src/server/`

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 2 | `board.rs`・`page.rs` | 看板やタスクの表示が崩れる |
| 3 | `calls.rs`・`cleanup.rs`・`disk.rs`・`load.rs`・`tickets.rs` | 記録や作業中の変更が消える |
| 3 | `codex_queue.rs`・`deliver.rs`・`leftover.rs`・`pty.rs`・`questions.rs`・`remind.rs`・`requests.rs`・`room.rs`・`sessions.rs`・`waits.rs`・`wake.rs`・`windows.rs` | 仕事の開始や再開、通知の配信が止まる |
| 4 | `adopt.rs`・`gate_steps.rs`・`merge_steps.rs`・`permits.rs`・`roles.rs`・`scope.rs` | 承認や役の確認を誤り、操作やマージを許す |
| 4 | `cloud.rs`・`naming.rs`・`operate.rs`・`phone.rs`・`reverts.rs`・`runs.rs`・`usage.rs`・`watch.rs` | チケットや依頼が外部に渡るか、別の端末から操作できる |
| 4 | `flows.rs`・`queue.rs`・`routines.rs`・`screen_conn.rs`・`start.rs`・`steps.rs`・`task_new.rs`・`tasks.rs` | 依頼を取り違えてコマンドやエージェントを実行する |

## 端末と PTY

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 2 | `crates/garenne-pty/src/screen.rs`・`crates/garenne-vt/src/lib.rs`・`crates/garenne-vt/src/main.rs`・`crates/garenne-vt/src/shim.c` | 端末の表示や復元した画面が崩れる |
| 3 | `crates/garenne-pty/src/client.rs`・`crates/garenne-pty/src/lib.rs`・`crates/garenne-pty/src/proto.rs`・`crates/garenne-pty/src/viewers.rs` | 端末への接続や実行中の仕事が止まる |
| 4 | `crates/garenne-pty/src/main.rs`・`crates/garenne-pty/src/open.rs`・`crates/garenne-pty/src/server.rs` | 端末で動かすコマンドや入力を許す相手が変わる |
| 4 | `crates/garenne-vt/build.rs` | リンクするライブラリが変わる |

## `app/`

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 1 | `Sources/Garenne/AnswerTest.swift`・`Sources/Garenne/HandedTest.swift`・`Sources/Garenne/KanbanDragTest.swift`・`Sources/Garenne/KanbanSpeedTest.swift`・`Sources/Garenne/KanbanTest.swift`・`Sources/Garenne/PaletteTest.swift`・`Sources/Garenne/SheetTest.swift`・`Sources/Garenne/SlidesTest.swift` | 画面のテストで不具合を見逃す |
| 2 | `Icon/AppIcon.png`・`Icon/artwork.png`・`Sources/GarenneLogic/AskLine.swift`・`Sources/GarenneLogic/CheatSheet.swift`・`Sources/GarenneLogic/Keys.swift`・`Sources/GarenneLogic/PictureFit.swift`・`Sources/GarenneLogic/SlideDeck.swift`・`Sources/GarenneLogic/TerminalColumn.swift`・`Sources/UsageBar/UsageBar.swift` | アイコンやキーの一覧、画像の配置や使用量の表示が崩れる |
| 4 | `Package.swift`・`Sources/Packaging/Packaging.swift` | アプリのビルドや配布物が変わる |
| 4 | `Sources/Backstage/Backstage.swift`・`Sources/Hush/hush.c`・`Sources/Hush/include/hush.h`・`Sources/WindowShot/Settling.swift`・`Sources/WindowShot/WindowShot.swift`・`Sources/hushcheck/main.swift`・`Sources/trialwatch/main.swift` | 画面の記録やテスト中の操作が許可した範囲を越える |

## `app/Sources/Garenne/`

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 2 | `FileLink.swift`・`FlowStrip.swift`・`Front.swift`・`IdleTerminal.swift`・`ImageDisplay.swift`・`Monitor.swift`・`NoticeText.swift`・`Overview.swift`・`Picker.swift`・`Pictures.swift`・`Sheet.swift`・`StatusBar.swift`・`Switcher.swift`・`Tucked.swift`・`Viewer.swift` | ペインや一覧、画像の表示が崩れる |
| 3 | `Board.swift`・`Kanban.swift`・`KanbanDetail.swift`・`KanbanRoutines.swift`・`Slides.swift` | チケットや定期実行の設定、既読の位置が失われる |
| 3 | `DeskWatch.swift`・`FrameWatch.swift`・`Notifier.swift`・`RunLog.swift`・`SelfTestShot.swift`・`WindowRecorder.swift` | 記録や通知が失われる |
| 3 | `Panes.swift`・`ScreenProtocol.swift`・`Sessions.swift`・`TaskPage.swift` | セッションや画面からの依頼が止まる |
| 4 | `Answer.swift`・`AskPane.swift`・`Asks.swift`・`Commands.swift`・`GarenneApp.swift`・`GhosttyRuntime.swift`・`LoginEnvironment.swift`・`Palette.swift`・`Phone.swift`・`ScreenClient.swift`・`TerminalNSView.swift` | 承認の返事や端末への入力を違う相手に渡す |
| 4 | `Handed.swift`・`PicturePick.swift`・`Quote.swift` | 選んでいない資料までエージェントに渡す |

## `ios/`

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 2 | `App/AskText.swift`・`App/Assets.xcassets/AppIcon.appiconset/AppIcon.png`・`App/Assets.xcassets/AppIcon.appiconset/Contents.json`・`App/Assets.xcassets/Contents.json`・`App/LicensesView.swift`・`App/TerminalScreen.swift`・`Kit/Sources/GarenneKit/Block.swift`・`Kit/Sources/GarenneKit/PictureSize.swift`・`Kit/Sources/GarenneKit/Round.swift`・`Kit/Sources/GarenneKit/Swipe.swift` | 画面の表示やスワイプの動きが崩れる |
| 3 | `Kit/Sources/GarenneKit/Notice.swift` | 未読の通知を消す |
| 4 | `App/Garenne.entitlements`・`App/Info.plist`・`Config.xcconfig`・`Garenne.xcodeproj/project.pbxproj`・`Kit/Package.swift`・`Local.example.xcconfig`・`Terminal/Generated/Quiet.swift`・`Terminal/Generated/SwiftTermBuildInfo.swift`・`Terminal/Generated/SwiftTermTerminfo.swift`・`Terminal/Package.swift` | ビルドの設定やアプリの権限が変わる |
| 4 | `App/AsksView.swift`・`App/Bell.swift`・`App/BoardView.swift`・`App/GarenneApp.swift`・`App/PairView.swift`・`App/Passage.swift`・`App/RemoteView.swift`・`App/RunView.swift`・`App/ScanView.swift`・`Kit/Sources/GarenneKit/Board.swift` | 返事や操作を違う端末に送信する |
| 4 | `Kit/Sources/GarenneKit/Address.swift`・`Kit/Sources/GarenneKit/Door.swift`・`Kit/Sources/GarenneKit/Keep.swift`・`Kit/Sources/GarenneKit/Line.swift`・`Kit/Sources/GarenneKit/Mac.swift`・`Kit/Sources/GarenneKit/PhoneProtocol.swift`・`Kit/Sources/GarenneKit/Remote.swift`・`Kit/Sources/GarenneKit/Seal.swift`・`Kit/Sources/GarenneKit/Tailnet.swift` | 接続先や本人確認を誤り、端末の外に情報が出る |

## `scripts/`

| 段 | ファイル | 間違えたときに起きること |
|---|---|---|
| 1 | `accept-mcp.py`・`app-swap-test.sh`・`ios-device-test.py`・`ios-sim-test.py`・`verify-agent.py`・`verify-tailscaled.py` | テスト用のデータで誤りを見逃す |
| 4 | `app-bundle.sh`・`app-release.sh`・`app.sh`・`ci-cache-key.sh`・`ci-cache.sh`・`ghosttykit.sh`・`ios.sh`・`release-notes.sh`・`release.sh`・`swiftterm.sh` | ビルドや署名、配布する内容が変わる |
| 3 | `app-swap.sh` | アプリの入れ替えで作業が止まる |
| 4 | `ios-device.py`・`ios-sim.py`・`mutants.sh`・`verify-all.sh`・`verify.sh` | 端末や外部サービスで意図しない操作を実行する |
