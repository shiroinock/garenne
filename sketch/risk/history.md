# 過去の PR に当てた結果

`python3 sketch/risk/risk.py write` が書いたもの(手で直さない)。

main のマージ済みの PR 120 本(#88〜#213)。マージのコミットと、その1つめの親との差分に、いまの表を当てた。

| 段 | 本数 | 迷ったものを全部1つ軽くすると |
|---|---|---|
| 1 | 1 | 1 |
| 2 | 0 | 0 |
| 3 | 2 | 3 |
| 4 | 117 | 116 |

- 段4 のうち、決めたのが、いまは無いファイル(消したか名前を変えた。表に無いので段4)だけのもの:0 本
- 段4 のうち、決めたファイルが1つだけのもの:10 本、2つのもの:3 本

## 段4 を決めたファイル(多い順に 15)

| ファイル | 本数 |
|---|---|
| `README.md` | 92 |
| `docs/verify/app.md` | 39 |
| `crates/garenne/src/lib.rs` | 32 |
| `crates/garenne/src/main.rs` | 31 |
| `app/Sources/Garenne/Panes.swift` | 25 |
| `crates/garenne/src/screen.rs` | 23 |
| `crates/garenne/src/server.rs` | 23 |
| `scripts/verify.sh` | 23 |
| `crates/garenne/src/proto.rs` | 22 |
| `app/Sources/Garenne/GarenneApp.swift` | 21 |
| `app/Sources/Garenne/ScreenProtocol.swift` | 20 |
| `schema/screen.json` | 20 |
| `crates/garenne/src/server/screen_conn.rs` | 18 |
| `app/Sources/Garenne/Sessions.swift` | 17 |
| `crates/garenne/src/server/tickets.rs` | 17 |

## 段4 の中で、聞かなくてよいと言えそうなまとまり

`candidates.toml` に書いた候補(決めていない)。認めたとして、段4 でなくなる PR の数。

| まとまり | 当たる PR | これだけ認めると | わけ |
|---|---|---|---|
| 型から書き出したファイル | 23 | 0 | Rust の型と1字でも違えば、screen.rs と server/phone.rs の試験が落ちる。見るべきなのは元の型のほうで、そちらは段4 のまま残る |
| lib.rs の、部品を並べる行 | 30 | 0 | `pub mod 名前;` を足すだけでは、何も動かない。足した部品そのものは、表に無いので段4 になる |
| README の、画面と iPhone の見え方の説明 | 29 | 0 | 人が読む使い方で、エージェントの決まりとコマンドは別の節にある。節で見分けるより、別の文書に分けるほうが確か |
| 実機チェックの手順を足すだけの変更 | 20 | 0 | 確かめることが増えるだけで、前からの確かめは減らない。ただし、足した手順をエージェントが確認なしに流すので、認めるなら、流すコマンドを scripts/verify.sh の口だけに絞ってから |
| 試しのビルドだけに入る画面の手順 | 14 | 0 | 配るアプリ(release)には入らない。ただし、置き場の外で流すと本物の本体に答えや着手を送れるので、認めるなら、手順のほうに「置き場の中か」の確かめを足してから |
| 全部 | 77 | 0 | |

## PR ごと

| 番号 | 題 | 段 | 決めたファイル |
|---|---|---|---|
| #208 | 重い処理の列が、要ることを満たす実行先を選んで流す | 4 | `README.md`・`crates/garenne/src/far.rs`・`crates/garenne/src/far_serve.rs` ほか8 |
| #211 | 試しの置き場を garenne の管理下に作り、本体が古さと量で片付ける | 4 | `README.md`・`crates/garenne/src/lib.rs`・`crates/garenne/src/main.rs` ほか8 |
| #203 | マージの許しを取り消すかの判断を、本体を立てずに確かめる | 4 | `crates/garenne/src/access.rs`・`crates/garenne/src/lib.rs`・`crates/garenne/src/recall.rs` ほか2 |
| #213 | 待ち行列が本体の層(server)を使わないようにする | 4 | `crates/garenne/src/lib.rs`・`crates/garenne/src/proto.rs`・`crates/garenne/src/queue.rs` ほか1 |
| #206 | 定期の作業を看板に移し、右のサイドバーを無くす | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか21 |
| #197 | マージは、いつも人が決める。質問に、ふつうと違うところと、前に答えたことを並べる | 4 | `README.md`・`crates/garenne/src/ask_words.rs`・`crates/garenne/src/flow.rs` ほか18 |
| #204 | PR が下書きのあいだは、CI を x86_64-linux だけにする | 4 | `.github/workflows/ci.yml`・`AGENTS.md` |
| #205 | 枠の cargo の置き場から、使わなくなった古い世代を、本体が消す | 4 | `README.md`・`crates/garenne/src/lib.rs`・`crates/garenne/src/server/cleanup.rs` ほか1 |
| #207 | iPhone:Mac のターミナルを開いて打つ | 4 | `.gitignore`・`README.md`・`ios/App/AsksView.swift` ほか14 |
| #195 | いまの作業フォルダの中身を、別の Mac に送って検査を流せるようにする(手で試す形) | 4 | `README.md`・`crates/garenne/src/far.rs`・`crates/garenne/src/far_serve.rs` ほか3 |
| #202 | Mac と iPhone のアプリの組み立てを、CI で見る | 4 | `.github/workflows/ci.yml`・`AGENTS.md`・`scripts/ghosttykit.sh` |
| #201 | 通知:片方で答えたら、もう片方の通知も消す | 4 | `README.md`・`crates/garenne/src/push.rs`・`crates/garenne/src/server/phone.rs` ほか4 |
| #200 | 実機チェックの前後で共用の設定を比べ、push・マージの前に送り先を確かめる | 4 | `README.md`・`crates/garenne/src/access.rs`・`crates/garenne/src/git_gate.rs` ほか8 |
| #194 | 通知:op には、1Password の説明書に載っている指定だけを渡す | 4 | `README.md`・`crates/garenne/src/push.rs`・`crates/garenne/src/server/phone.rs` ほか1 |
| #196 | iPhone の質問:またいで選べ、答えに引用でき、書きながら読める | 4 | `README.md`・`ios/App/AskText.swift`・`ios/App/BoardView.swift` ほか5 |
| #192 | スマホに操作を許すボタンと、操作中の表示を Mac の画面に出す | 4 | `README.md`・`app/Sources/Garenne/GarenneApp.swift`・`app/Sources/Garenne/Panes.swift` ほか5 |
| #191 | エージェントの git に包みを置き、共用のリポジトリの設定への書き込みを断る | 4 | `README.md`・`crates/garenne/src/git_gate.rs`・`crates/garenne/src/lib.rs` ほか4 |
| #193 | codex の包みが、ほかの包みを本物とみなして呼び続けないようにする | 4 | `crates/garenne/src/codex_gate.rs` |
| #185 | スマホからの操作:確かめを通ったつなぎにターミナルを流す(許すボタンは、まだ無い) | 4 | `README.md`・`app/Sources/Garenne/ScreenProtocol.swift`・`crates/garenne/src/operate.rs` ほか9 |
| #189 | 残りの枠を見て、段とレビューを Claude と Codex に振り分ける | 4 | `README.md`・`crates/garenne/src/flow.rs`・`crates/garenne/src/lib.rs` ほか11 |
| #190 | コマンドパレット(⌘⇧P)と、⌘P の切り替えの画面・⌘W の直し | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか12 |
| #187 | スマホが使っているターミナルを Mac で崩して出さず、キーを打つと戻るようにする | 4 | `README.md`・`crates/garenne-pty/src/server.rs` |
| #188 | 看板を捨てずに隠しておき、開くのを速くする | 4 | `app/Sources/Garenne/Kanban.swift`・`app/Sources/Garenne/KanbanDetail.swift`・`app/Sources/Garenne/KanbanTest.swift` ほか3 |
| #186 | iPhone の登録のときに、操作のための鍵を作って公開鍵を渡す | 4 | `README.md`・`ios/App/GarenneApp.swift`・`ios/App/Info.plist` ほか4 |
| #183 | 質問の文を、本番の3件を見て直す | 4 | `README.md`・`crates/garenne/src/ask.rs`・`crates/garenne/src/ask_words.rs` ほか3 |
| #184 | Xcode のプロジェクトを、Xcode が整えた形にする | 4 | `ios/Garenne.xcodeproj/project.pbxproj` |
| #179 | スマホからの操作の守り:端末の鍵での確かめ・段・時間切れ(できることは、まだ無い) | 4 | `Cargo.lock`・`README.md`・`app/Sources/Garenne/ScreenProtocol.swift` ほか13 |
| #180 | 答え終えた質問のペインからの引用も、その質問のリードに入れる | 4 | `app/Sources/Garenne/AnswerTest.swift`・`app/Sources/Garenne/Quote.swift`・`docs/verify/app.md` |
| #182 | 通知の試験を、混んだ Mac でも落ちないようにする | 3 | `crates/garenne/tests/core/phone.rs` |
| #181 | チケットに短い名前を付け、リードの呼び名とリソースモニターで使う | 4 | `README.md`・`app/Sources/Garenne/ScreenProtocol.swift`・`crates/garenne/src/access.rs` ほか20 |
| #175 | 答えるモードの質問を、ペインか新しいワークスペースに出す | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか11 |
| #178 | スマホの登録を取り消したら、通知の届け先もその場で捨てる | 4 | `crates/garenne/src/server/phone.rs` |
| #176 | リソースモニターから、列のものを先に流す・取り下げる・止める | 4 | `README.md`・`app/Sources/Garenne/ScreenProtocol.swift`・`app/Sources/Garenne/Sessions.swift` ほか9 |
| #177 | 通知:op が返らなければ1回で止めて窓口に知らせる | 4 | `README.md`・`crates/garenne/src/main.rs`・`crates/garenne/src/push.rs` ほか1 |
| #174 | iPhone のアプリで、候補のチケットを「着手してよい」にできるようにする | 4 | `README.md`・`ios/App/AskText.swift`・`ios/App/AsksView.swift` ほか6 |
| #173 | 選んだエージェント・モデル・重さ・わけを、セッションと段に記録する | 4 | `README.md`・`crates/garenne/src/flow.rs`・`crates/garenne/src/lib.rs` ほか17 |
| #171 | 止まった作業の質問:本体を立て直しても続きから数え、窓口がいなければ人に聞く | 4 | `README.md`・`crates/garenne/src/ask.rs`・`crates/garenne/src/server.rs` ほか2 |
| #172 | 答え待ちを iPhone に通知する | 4 | `Cargo.lock`・`README.md`・`crates/garenne/Cargo.toml` ほか16 |
| #170 | 右下の「重い処理」を押すと、リソースモニターと作業のキューを見せる | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/Panes.swift` ほか11 |
| #166 | 止まった作業の質問を、要るときだけ人に出し、文でも答えられるようにする | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/Notifier.swift` ほか15 |
| #168 | シミュレーターは、人がよいと言ったときだけ立てる | 4 | `.gitignore`・`README.md`・`crates/garenne/src/client.rs` ほか7 |
| #169 | 止めるときは、親から先に合図を送る(途中で止めた仕事が、成功で終わらないように) | 3 | `crates/garenne/src/process.rs` |
| #167 | iPhone のアプリで、あとに回したことが動きで分かるようにする | 4 | `README.md`・`docs/verify/ios.md`・`ios/App/AsksView.swift` ほか2 |
| #165 | 作業が止まったときの質問を、いきなり読んでも分かる文にする | 4 | `README.md`・`app/Sources/Garenne/NoticeText.swift`・`app/Sources/Garenne/Notifier.swift` ほか23 |
| #158 | プロファイルの段階に、エージェントとモデルの候補を並べて書けるようにする | 4 | `README.md`・`crates/garenne/src/main.rs`・`crates/garenne/src/profile.rs` ほか4 |
| #163 | 使用量の表示に、期間の進み具合と消費のペースを出す | 4 | `README.md`・`app/Sources/Garenne/ScreenProtocol.swift`・`app/Sources/Garenne/Sessions.swift` ほか8 |
| #164 | 本体を入れ替えるとき、終わりかけの前の本体につないで、新しい本体を立てないままにしない | 4 | `crates/garenne/src/client.rs` |
| #160 | 看板の速さの試しを直し、ふつうの版のアプリを試しに使えないようにする | 4 | `app/Sources/Garenne/Panes.swift`・`app/Sources/Garenne/Sidebar.swift`(いまは無い)・`docs/verify/app.md` ほか1 |
| #159 | 看板に「マージ待ち」を出し、済みにした PR が取り消されたら窓口に知らせる | 4 | `README.md`・`app/Sources/Garenne/Kanban.swift`・`app/Sources/Garenne/ScreenProtocol.swift` ほか11 |
| #161 | routine が、使用量を聞くあいだに時刻が進んだ回を、古い数字で見送らないようにする | 4 | `crates/garenne/src/server/routines.rs` |
| #153 | サイドバーの「待っている」を無くし、答えた跡を答えるモードに出す | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか7 |
| #156 | 使用量のペースの計算を、1か所にまとめる | 4 | `crates/garenne/src/lib.rs`・`crates/garenne/src/pace.rs`・`crates/garenne/src/spare.rs` |
| #150 | CI に、署名付きの Nix のキャッシュを入れる(書くのは main だけ) | 4 | `.github/nix-cache.pub`・`.github/workflows/cache.yml`・`.github/workflows/ci.yml` ほか4 |
| #157 | 看板を軽くする:変わった札だけを描き直す | 4 | `app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/Kanban.swift`・`app/Sources/Garenne/Panes.swift` ほか4 |
| #155 | 手元の組み立てで、途中のファイルを target に溜めない | 4 | `Cargo.toml` |
| #154 | iPhone のアプリで質問に答え、1つのコマンドで iPhone に入れられるようにする | 4 | `README.md`・`docs/verify/ios.md`・`ios/App/AskText.swift` ほか9 |
| #151 | 答えるモード:いまどこにいるかを見せ、キーだけで選べるようにする | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか2 |
| #147 | Rust の組み立てを速くする:試験用のプロファイルと、デバッグ情報を減らす | 4 | `Cargo.toml`・`crates/garenne-vt/build.rs`・`flake.nix` |
| #148 | サイドバーの「知らせ」を無くし、窓口が受け取れていないときだけ人に知らせる | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/Asks.swift` ほか16 |
| #149 | チケットの済みを、PR のマージから本体が決める | 4 | `README.md`・`crates/garenne/src/access.rs`・`crates/garenne/src/main.rs` ほか14 |
| #152 | 手元の検査を軽いものだけにし、重い2つは CI に任せる | 4 | `.garenne/policy.toml` |
| #145 | エージェントの使う Codex を履歴に残さず、garenne review で頼めるようにする | 4 | `README.md`・`crates/garenne/src/auth.rs`・`crates/garenne/src/codex_gate.rs` ほか12 |
| #146 | 持ち手:端末の大きさを、最後に人が触った画面に合わせる | 4 | `README.md`・`crates/garenne-pty/src/lib.rs`・`crates/garenne-pty/src/server.rs` |
| #141 | iPhone のアプリの最初の版:登録して、質問の一覧を見る | 4 | `.garenne/policy.toml`・`.gitignore`・`AGENTS.md` ほか24 |
| #143 | エージェントの立てるブラウザを、いつも窓なしにする | 4 | `README.md`・`crates/garenne/src/client.rs`・`crates/garenne/src/lib.rs` ほか9 |
| #144 | CI:Mac(aarch64-darwin)の検査も GitHub で流す | 4 | `.github/workflows/ci.yml`・`AGENTS.md` |
| #142 | Mac の重さを、仕事ごとに集めて残す | 4 | `README.md`・`crates/garenne/src/lib.rs`・`crates/garenne/src/main.rs` ほか2 |
| #138 | 選んだ画像を、引用と同じキーでプロンプトに入れる | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか13 |
| #137 | Mac の画面に、答えるモードを足す | 4 | `README.md`・`app/Sources/Garenne/Answer.swift`・`app/Sources/Garenne/AnswerTest.swift` ほか15 |
| #134 | 守りの文書:スマホからできることを、端末ごとの段にする | 4 | `docs/SECURITY.md` |
| #139 | ほかのセッションからの知らせは、種類が info でも窓口を起こす | 4 | `README.md`・`crates/garenne/src/server/deliver.rs`・`crates/garenne/src/server/wake.rs` ほか2 |
| #140 | 試しの garenne を、人の画面に絶対に出さない | 4 | `AGENTS.md`・`README.md`・`app/Package.swift` ほか5 |
| #136 | 待っているリードが次を始めるとき、列の待ちの数で断らない | 4 | `README.md`・`crates/garenne/src/room.rs`・`crates/garenne/src/server/room.rs` ほか5 |
| #135 | スマホの Web の画面を片付け、口をネイティブアプリだけのものにする | 4 | `README.md`・`app/Sources/Garenne/Phone.swift`・`app/Sources/Garenne/ScreenProtocol.swift` ほか16 |
| #133 | レビューと実機チェックに、その PR のチケットの説明を渡す | 4 | `README.md`・`crates/garenne/src/flow.rs`・`crates/garenne/src/gate.rs` ほか11 |
| #124 | スマホで看板を見て、候補を着手してよいにする | 4 | `README.md`・`app/Sources/Garenne/Phone.swift`・`crates/garenne/phone/app.css`(いまは無い) ほか6 |
| #118 | スマホで、人を待っている質問に答え、リードの様子を見る | 4 | `Cargo.lock`・`README.md`・`app/Sources/Garenne/GarenneApp.swift` ほか29 |
| #117 | 守りの文書:スマホの口(tailnet の中だけの待ち受け)を足す | 4 | `docs/SECURITY.md` |
| #132 | 任せる範囲の表を持ち、人だけが変えられるようにする | 4 | `README.md`・`crates/garenne/src/access.rs`・`crates/garenne/src/lib.rs` ほか16 |
| #131 | 積んだ PR に、下がマージされたら取り込みを頼んで CI を始める | 4 | `README.md`・`crates/garenne/src/github.rs`・`crates/garenne/src/main.rs` ほか7 |
| #130 | 待っているリードが、未着手のチケットをもう1つのタスクとして自分で始められるようにする | 4 | `README.md`・`crates/garenne/src/access.rs`・`crates/garenne/src/gate.rs` ほか14 |
| #129 | TODO を、人が着手してよいと言ったものだけにする | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/Kanban.swift` ほか18 |
| #128 | アプリで、リードが持つ2つのタスクの両方を示す | 4 | `app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/Notifier.swift`・`app/Sources/Garenne/Sessions.swift` ほか1 |
| #125 | タスクを2つ持つセッションの頼みが、どちらのタスクのことかを、いるフォルダで決める(土台) | 4 | `README.md`・`crates/garenne/src/access.rs`・`crates/garenne/src/client.rs` ほか22 |
| #127 | 看板で、TODO の書き足し・並べ替えと、候補を選ぶのをできるようにする | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/Kanban.swift` ほか13 |
| #126 | 質問に、答えが出るまで止まるものを書けるようにする | 4 | `README.md`・`crates/garenne/src/main.rs`・`crates/garenne/src/proto.rs` ほか3 |
| #122 | 実機チェックの段が、何に時間を使っているかを分けて出す | 4 | `README.md`・`crates/garenne/src/flow.rs`・`crates/garenne/src/lib.rs` ほか7 |
| #121 | リードが待っている時間と、何を待っていたかを記録し、stats に出す | 4 | `README.md`・`crates/garenne/src/flow.rs`・`crates/garenne/src/gate.rs` ほか7 |
| #123 | アプリの立てた子が落ちたときに、アプリまで終わらないようにする | 4 | `README.md`・`app/Package.swift`・`app/Sources/Garenne/GarenneApp.swift` ほか3 |
| #120 | 「-」なら標準入力から読む形に、長い文を受ける引数をそろえる | 4 | `README.md`・`crates/garenne/src/main.rs`・`crates/garenne/src/task.rs` ほか2 |
| #119 | 短い検査を、重い検査と並べて先に流す | 4 | `README.md`・`crates/garenne/routines/fast-checks.toml`・`crates/garenne/routines/speed-up.toml` ほか7 |
| #110 | 人への質問を1種類ずつ見直し、直してやり直すだけのものを人に出さない | 4 | `README.md`・`crates/garenne/src/ask.rs`・`crates/garenne/src/flow.rs` ほか11 |
| #116 | 試しの garenne と試験の git が、人の認証とキーチェーンを使わないようにする | 4 | `crates/garenne/tests/core/harness.rs`・`docs/verify/core.md`・`scripts/verify.sh` |
| #115 | 片付いた候補を、マージ済みの PR を根拠に済みにできるようにする | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/Kanban.swift` ほか6 |
| #114 | アプリの版を、コミットの日とコミットにする | 4 | `README.md`・`app/Sources/Garenne/GarenneApp.swift`・`crates/garenne/src/lib.rs` ほか3 |
| #113 | リードを、人数でなく Mac と枠の空き具合で始める | 4 | `README.md`・`crates/garenne/src/ask.rs`・`crates/garenne/src/lib.rs` ほか16 |
| #112 | 画面の口の版が、ほかの枝と同じ番号になったら気付くようにする | 4 | `README.md`・`crates/garenne/src/screen.rs`・`schema/revisions.txt` |
| #111 | 看板:窓いっぱいに重ねて、チケットを5列で見る(見る・答える) | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/Board.swift` ほか20 |
| #109 | 人への質問は、待つ条件が済んでから初めて出す | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/FlowStrip.swift` ほか16 |
| #108 | 試しの画面が、自分の窓を自分で撮る(画面収録の許可を要らなくする) | 4 | `app/Package.swift`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/GarenneApp.swift` ほか10 |
| #107 | PR・ワークフロー・質問・報告が、どのチケットのものかを記録に残す | 4 | `README.md`・`app/Sources/Garenne/ScreenProtocol.swift`・`crates/garenne/src/ask.rs` ほか21 |
| #105 | ペインを開き直したとき、履歴と端末のモードを元どおりに戻す | 4 | `Cargo.lock`・`Cargo.toml`・`README.md` ほか9 |
| #106 | 質問や報告の文に書かれた画像を、その場に並べて出す | 4 | `app/Sources/Garenne/Inbox.swift`(いまは無い)・`app/Sources/Garenne/Panes.swift`・`app/Sources/Garenne/Pictures.swift` ほか2 |
| #104 | 人が質問に答えたら、窓口にも知らせる(窓口は起こさない) | 4 | `README.md`・`app/Sources/Garenne/Inbox.swift`(いまは無い)・`app/Sources/Garenne/ScreenProtocol.swift` ほか8 |
| #103 | 記録の点検(garenne doctor):記録の壊れ・残ったプロセス・使っていない枠を見つけて出す | 4 | `README.md`・`crates/garenne/src/lib.rs`・`crates/garenne/src/main.rs` ほか8 |
| #102 | 選んだ文を引用して、入力欄に入れる(⌘⇧C) | 4 | `README.md`・`app/Sources/Garenne/GarenneApp.swift`・`app/Sources/Garenne/GhosttyRuntime.swift` ほか4 |
| #101 | 1つの仕事の中身(頼んだこと・PR・工程・決めたこと・画像)を、画面でまとめて見られるようにする | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/FlowStrip.swift` ほか23 |
| #99 | 一覧から戻るときのチラつきと、サイドバーの最初の重さを無くす | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/Inbox.swift`(いまは無い) ほか5 |
| #100 | routines のフォルダが読めなくても、チケットの一覧を出す | 4 | `crates/garenne/src/server/board.rs` |
| #98 | 週の枠が余りそうなときだけ始まる routine を足す | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/ScreenProtocol.swift` ほか16 |
| #97 | macOS の通知で、あなたの答えを待っていることを知らせる | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/GarenneApp.swift` ほか5 |
| #96 | ⌘P の木に、動いている副エージェントを出す | 4 | `README.md`・`app/Sources/Garenne/ScreenProtocol.swift`・`app/Sources/Garenne/Switcher.swift` ほか11 |
| #95 | 人へのレビュー依頼を、決まった形で出す | 4 | `README.md`・`app/Sources/Garenne/Panes.swift`・`crates/garenne/src/ask.rs` ほか13 |
| #94 | ワークスペースの一覧を、ズームで開け閉めする | 4 | `README.md`・`app/Sources/Garenne/GarenneApp.swift`・`app/Sources/Garenne/Panes.swift` ほか2 |
| #93 | サイドバーを、はじめからガラスに見える1つの動きで、押してすぐ出す | 4 | `README.md`・`app/Sources/Garenne/Board.swift`・`app/Sources/Garenne/Sidebar.swift`(いまは無い) ほか1 |
| #92 | 下のステータスバーに、Claude と Codex の使用量と、重い処理の列を出す | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/GarenneApp.swift` ほか17 |
| #91 | ビューワーの画像を、拡大・縮小できるようにする | 4 | `README.md`・`app/Sources/Garenne/ImageDisplay.swift`・`app/Sources/Garenne/Panes.swift` ほか3 |
| #90 | マウスを受けるプログラムの中でも、⌘クリックと⌃クリックでリンクを開く | 4 | `README.md`・`app/Sources/Garenne/GhosttyRuntime.swift`・`app/Sources/Garenne/Panes.swift` ほか1 |
| #88 | 質問・知らせ・チケットを、右のサイドバー1本にまとめる | 4 | `README.md`・`app/Sources/Garenne/Asks.swift`・`app/Sources/Garenne/Board.swift` ほか7 |
| #89 | SwiftUI で引っかかったことを書き残す | 1 | `docs/swiftui.md` |
