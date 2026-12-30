# 混ざっている建物

`python3 sketch/risk/risk.py write` が、`mixed.toml` と過去の PR から書いたもの(手で直さない)。分ける作業は、していない。

1つのファイルに、軽い段の仕事と重い段の仕事が同居しているもの 32 件のうち、よく触られる順に 15 件(過去の PR 120 本)。

- **軽い側も**:その PR が、そのファイルの軽い側を少しでも触っていた本数
- **軽い側だけ**:その PR が、そのファイルの軽い側だけを触っていた本数。分けていれば、そのファイルが段を重くしなかった
- **段2 に下がる**:そのファイルだけを分けていたら、PR 全体が段2 以下になった本数

| ファイル | いまの段 | 触った PR | 軽い側も | 軽い側だけ | 段2 に下がる | 軽い側 | 重い側 | 分ける所 |
|---|---|---|---|---|---|---|---|---|
| `README.md` | 4 | 92 | 40 | 29 | 0 | 画面と iPhone のアプリの、見え方と使い方の説明 | 開発の決まり・片付け・許し・CI の鍵・エージェントが従うタスクの進め方 | 見え方の説明を docs/ の別の文書に移し、決まりとコマンドは README に残す |
| `crates/garenne/src/main.rs` | 4 | 31 | 1 | 0 | 0 | 定義とプロファイルのファイルを読んで、一覧・中身・間違いを端末に出すだけの仕事。workflow と profile(呼ぶのは run だけで、答えを本体は使わない) | コマンドの振り分けと本体への頼み。main、run、task_cmd、decision_cmd、task_id_for、role_of、start_by_tier、judgements、print_asks、print_task、trials_cmd など | workflow と profile の表示を、routine_cmd.rs と同じように別のファイルに出す。no_profiles は start_by_tier も使うので、公開して呼ぶ |
| `app/Sources/Garenne/Panes.swift` | 4 | 25 | 1 | 0 | 0 | 分割の線と枠の形・色・余白(SplitView・PaneEdges・PaneFrame)。比率は Workspace.setRatio に渡すだけで、そちらで範囲に収める。ほかの使う側(Overview・Answer・GarenneApp)も、枠の見た目にだけ使う | ペインの開け閉め・止める・並べ方の保存(Workspace)、ターミナルの載せ替えとキーの受け手(TerminalStore・TerminalContainer・TerminalHost・FocusSink)、つなぐかの分け方(PaneView) | PaneEdges・SplitView・PaneFrame を、枠と分割の見た目のファイルに出す |
| `crates/garenne/src/screen.rs` | 4 | 23 | 1 | 0 | 0 | 工程の並びと何回目かを組み立てて見せるだけの仕事と、その表示の型(FlowStrip・看板の札・スマホの工程の印に使う。マージの質問の「通ったもの」は ask_words.rs が別に作る) | 人の頼みと答えの形(ScreenRequest・ScreenOp・Reply・Snapshot)、版の幅(REVISION・MIN_REVISION)、変わったかの印(stamp)、リードの宛て先も持つ TaskView::of | 工程と PR の進み具合の型と steps・visit を別のファイルに出し、頼みの形・版・stamp・TaskView を残す |
| `app/Sources/Garenne/Sessions.swift` | 4 | 17 | 0 | 0 | 0 | セッションの行に出す、エージェントの状態の印と説明(ActivityBadge。使うのはこのファイルの SessionRow だけ) | 答え・役・立てる・止める・一覧の受け取り(SessionsModel)、CLI の呼び出し(GarenneCLI)、相手を見分ける名前と終わったかの判定(name・fullName・isEnded)、付けられる役(RoleName)、知らせの送り手の表示(NoticeBanner) | ActivityBadge だけを別のファイルに出す |
| `crates/garenne/src/server/tickets.rs` | 4 | 17 | 2 | 0 | 0 | 渡す先を決める材料を集めて見せる仕事(leads・changed)。使う側は garenne ticket leads の表示だけで、渡してよいかは givable と Give・Start の確かめが別に決める | 許しを確かめてチケットを動かす仕事(ticket_op・ticket_change・change・givable・shift)と、済みにする判断(fate_of・finish_all・settle_tickets・holds_ticket) | leads と changed を、材料を集めるだけのファイルに出す。told_room を呼ぶところは change に残す |
| `app/Sources/Garenne/Board.swift` | 4 | 13 | 2 | 0 | 0 | 状態と優先度の名前と色、ツールバーの印、一覧の枠。押しても看板を開くだけ | BoardState(sync・load・send・add・pick・unpick・order・cancel・turnOn・turnOff)と、頼みを書いて足す TicketForm、断られたわけを出す FailText | BoardState・TicketForm・FailText を残し、名前と色の extension・BoardBadge・card を見た目のファイルに移す |
| `crates/garenne/src/server/phone.rs` | 4 | 13 | 2 | 0 | 0 | スマホに、窓口とリードの様子(状態・工程・待ち・PR)を見せる形に直す仕事。agent・lead・AgentShown・LeadShown(state からだけ使われ、答えや着手の判断には使わない) | 相手と端末の確かめ・登録・答えと着手の受け付け・通知の送り・画像を渡す(admit・route・registered・pair・answer_from_phone・pick_from_phone・push_once・image)と、質問と候補を見せる state・board_for_phone | リードと窓口の見せ方だけを別のファイルに移し、質問(AskShown)と看板(TicketShown)は重い側に残す |
| `app/Sources/Garenne/Kanban.swift` | 4 | 12 | 3 | 0 | 0 | 札に載せる工程の丸・PR の印・マージ待ちの印を描くだけ(KanbanMarks・StepDots。使うのはこのファイルの KanbanCard だけ) | 札の列分けと質問の割り当て(KanbanItem)、着手・候補に戻す・並べ替え(KanbanState、KanbanRow、DropPlace)、キーを後ろのターミナルに渡さない守り(KanbanKeys)、許しのボタンの言葉(KanbanText) | KanbanMarks と StepDots(終わりのほうの、続いた2つの型)を別のファイルに出し、KanbanCard から呼ぶ |
| `crates/garenne/src/server/board.rs` | 4 | 12 | 2 | 0 | 0 | 看板の、チケットの無い仕事・終わった仕事の並べ方(board の中の with・held・loose・past と、LooseTask・TaskRef を作るところ)。見せるだけで、使う側は Mac の看板とスマホの表示 | チケットの中身と呼び名(ticket_view・Names・last_assignee)、オンにする前に人が見る routine の設定(RoutineCard を作るところ) | board から、チケットの無い仕事と終わった仕事を集める部分だけを関数にして、別のファイルに出す |
| `crates/garenne/src/queue.rs` | 4 | 11 | 2 | 0 | 0 | garenne queue の表示と、待つときの一言と、長さを読む形にすること(print・tell_waiting・length)。length を使う stats.rs・doctor.rs も、見せるだけ | 列の記録と順番(Queue・Job・Event)、送ってよいかの見立て(needs_of・Known・simple_commands)、流すこと(run・run_at・wait_turn) | 端末に出す文を作る3つの関数だけを別のファイルに出す(画面の一覧の view は、人が止める相手の番号を渡すので重い側に残す) |
| `app/Sources/Garenne/Switcher.swift` | 4 | 10 | 1 | 0 | 0 | 副エージェントの行・タスクの行・切り替えの画面を開くボタン。見せるか、画面を開くだけ | SwitcherState・SwitchTree・SwitcherOverlay・SessionMenu・StopAsk・WorkspaceMenu・WorkspaceAlerts(出す・止める・役を付ける)と、選んだものを動かすキーを受ける SearchField | 選べない行の見た目とボタンを別のファイルに移し、選ぶ・止める・役を付けるものを残す |
| `crates/garenne/src/stats.rs` | 4 | 10 | 9 | 0 | 0 | 前の期間と並べて、数字を人に見せるところ(report・print・Report・NOTES)。使うのは garenne stats の出力だけ | 引数を落とす kind、週の記録を書く keep_weekly、残る形(Period・Numbers など)、その中身を数える Records | 表示だけを別のファイルに出す。数える Records は、間違えた数字が週の記録に残るので、重い側に置く |
| `app/Sources/Garenne/Overview.swift` | 3 | 7 | 2 | 0 | 0 | タイルと縮小した絵を描くだけの部品(PaneSnapshots・TileGrid・WorkspaceTile・MiniPanes・TerminalMirror・Arrival・TilePlace・TileMark) | 開け閉めと移り先・命令の通り道・キーの受け手(OverviewState の open・leave・pick・move、OverviewOverlay のタップ、OverviewKeys) | 描くだけの部品を別のファイルに移し、OverviewState・OverviewOverlay・OverviewKeys を残す |
| `app/Sources/Garenne/StatusBar.swift` | 3 | 6 | 3 | 0 | 0 | 使用量のメーター・見込みのグラフ・時刻の文(見せるだけ) | 試しの手順(SelfTest.statusBar)。設定を書き、絵をファイルに書き出す | 試しの手順を別のファイルに移す |

15 件を全部分けていたら、段2 以下に下がった PR:**0 本**。32 件を全部分けていたら:**0 本**。

数え方:変わった行が、前と後の版の、軽い側の関数・型・見出し(`mixed.toml` の `names`)の中だけにあるかを見る。空行・読み込みの行・Rust の試験は数えない。昔の版で名前が違えば、重い側と数える(少なめに出る)。
