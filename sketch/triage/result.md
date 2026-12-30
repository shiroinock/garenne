# 過去の PR に当てた結果

`sketch/triage/run.sh` が書いたもの(手で直さない)。読み方と、読んで分かったことは [README.md](README.md)。

マージ済みの PR 60 本(#143〜#207)。手元の検査・実機チェック・レビューの記録は見られないので、**そろっていたとして**当てた。CI は、本物の結果。

## まとめ

| 判定 | 本数 |
|---|---|
| 入れる | 14 |
| 聞く | 46 |

1本に、わけがいくつも付くことがある。「それだけ」は、わけがその1つだけだった本数。

| わけ | 本数 | それだけ |
|---|---|---|
| だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている | 25 | 5 |
| 保存する記録の形が変わる | 21 | 0 |
| マージしてよいかの決まりに関わるファイルを変えている | 18 | 0 |
| 鍵・端末の登録・サインインに関わるファイルを変えている | 16 | 6 |
| 記録の書き方・読み方か、口の形に関わるファイルを変えている | 10 | 0 |
| 守りに関わるファイルを変えている | 8 | 1 |
| 配る物の作り方・署名に関わるファイルを変えている | 7 | 2 |
| 依存を足す | 2 | 0 |
| 版が変わったか見分けられない、依存のファイルを変えている | 2 | 0 |
| 依存の大きい版上げか、大きさの分からない変更 | 1 | 0 |

## PR ごと

| 番号 | 題 | 行数 | 判定 | わけ |
|---|---|---|---|---|
| #207 | iPhone:Mac のターミナルを開いて打つ | 1229 | **聞く** | 版が変わったか見分けられない、依存のファイルを変えている(`ios/Terminal/Package.swift`・`scripts/swiftterm.sh`)<br>配る物の作り方・署名に関わるファイルを変えている(`ios/Garenne.xcodeproj/project.pbxproj`・`scripts/ios.sh`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`ios/App/RemoteView.swift`・`ios/Kit/Sources/GarenneKit/Door.swift`・`ios/Kit/Sources/GarenneKit/Line.swift`・`ios/Kit/Sources/GarenneKit/Remote.swift`・`ios/Kit/Sources/GarenneKit/Seal.swift`) |
| #205 | 枠の cargo の置き場から、使わなくなった古い世代を、本体が消す | 458 | **聞く** | マージしてよいかの決まりに関わるファイルを変えている(`server/steps.rs`)<br>保存する記録の形が変わる(`target.rs`) |
| #204 | PR が下書きのあいだは、CI を x86_64-linux だけにする | 41 | **聞く** | マージしてよいかの決まりに関わるファイルを変えている(`AGENTS.md`)<br>守りに関わるファイルを変えている(`.github/workflows/ci.yml`) |
| #202 | Mac と iPhone のアプリの組み立てを、CI で見る | 93 | **聞く** | マージしてよいかの決まりに関わるファイルを変えている(`AGENTS.md`)<br>守りに関わるファイルを変えている(`.github/workflows/ci.yml`)<br>版が変わったか見分けられない、依存のファイルを変えている(`scripts/ghosttykit.sh`) |
| #201 | 通知:片方で答えたら、もう片方の通知も消す | 365 | **聞く** | 保存する記録の形が変わる(`push.rs`)<br>守りに関わるファイルを変えている(`docs/SECURITY.md`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`push.rs`・`server/phone.rs`・`ios/App/Bell.swift`・`ios/App/Info.plist`・`ios/Kit/Sources/GarenneKit/Notice.swift`) |
| #200 | 実機チェックの前後で共用の設定を比べ、push・マージの前に送り先を確かめる | 356 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`access.rs`・`git_gate.rs`・`shared.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`github.rs`・`server/gate_steps.rs`・`server/merge_steps.rs`・`server/steps.rs`・`task.rs`)<br>保存する記録の形が変わる(`task.rs`) |
| #197 | マージは、いつも人が決める。質問に、ふつうと違うところと、前に答えたことを並べる | 1224 | **聞く** | マージしてよいかの決まりに関わるファイルを変えている(`flow.rs`・`github.rs`・`merge.rs`・`permit.rs`・`scope.rs`・`scope_cmd.rs`・`server/flows.rs`・`server/gate_steps.rs`・`server/merge_steps.rs`・`task.rs`・`spec/merge_permit.qnt`・`spec/workflow_restart.qnt`)<br>保存する記録の形が変わる(`task.rs`) |
| #196 | iPhone の質問:またいで選べ、答えに引用でき、書きながら読める | 484 | 入れる |  |
| #195 | いまの作業フォルダの中身を、別の Mac に送って検査を流せるようにする(手で試す形) | 1431 | **聞く** | 保存する記録の形が変わる(`far.rs`・`far_serve.rs`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`far.rs`・`far_serve.rs`) |
| #194 | 通知:op には、1Password の説明書に載っている指定だけを渡す | 181 | **聞く** | 鍵・端末の登録・サインインに関わるファイルを変えている(`push.rs`・`server/phone.rs`) |
| #193 | codex の包みが、ほかの包みを本物とみなして呼び続けないようにする | 49 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`codex_gate.rs`) |
| #192 | スマホに操作を許すボタンと、操作中の表示を Mac の画面に出す | 233 | **聞く** | 守りに関わるファイルを変えている(`docs/SECURITY.md`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`app/Sources/Garenne/Phone.swift`・`server/phone.rs`) |
| #191 | エージェントの git に包みを置き、共用のリポジトリの設定への書き込みを断る | 569 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`git_gate.rs`・`server.rs`・`session.rs`・`windows.rs`) |
| #190 | コマンドパレット(⌘⇧P)と、⌘P の切り替えの画面・⌘W の直し | 1945 | **聞く** | 鍵・端末の登録・サインインに関わるファイルを変えている(`app/Sources/Garenne/Phone.swift`) |
| #189 | 残りの枠を見て、段とレビューを Claude と Codex に振り分ける | 551 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`review.rs`・`server/screen_conn.rs`・`server/start.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`flow.rs`・`server/steps.rs`)<br>保存する記録の形が変わる(`pick.rs`・`split.rs`) |
| #188 | 看板を捨てずに隠しておき、開くのを速くする | 254 | 入れる |  |
| #187 | スマホが使っているターミナルを Mac で崩して出さず、キーを打つと戻るようにする | 518 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`crates/garenne-pty/src/client.rs`・`crates/garenne-pty/src/server.rs`) |
| #186 | iPhone の登録のときに、操作のための鍵を作って公開鍵を渡す | 125 | **聞く** | 鍵・端末の登録・サインインに関わるファイルを変えている(`ios/App/Info.plist`・`ios/Kit/Sources/GarenneKit/Door.swift`・`ios/Kit/Sources/GarenneKit/Keep.swift`・`ios/Kit/Sources/GarenneKit/Mac.swift`・`ios/Kit/Sources/GarenneKit/Seal.swift`) |
| #185 | スマホからの操作:確かめを通ったつなぎにターミナルを流す(許すボタンは、まだ無い) | 1393 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`crates/garenne-pty/src/client.rs`・`server/screen_conn.rs`)<br>保存する記録の形が変わる(`operate.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/phone.json`・`schema/revisions.txt`・`schema/screen.json`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`operate.rs`・`server/operate.rs`・`server/phone.rs`) |
| #184 | Xcode のプロジェクトを、Xcode が整えた形にする | 158 | **聞く** | 配る物の作り方・署名に関わるファイルを変えている(`ios/Garenne.xcodeproj/project.pbxproj`) |
| #183 | 質問の文を、本番の3件を見て直す | 208 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`verify.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`ask.rs`・`server/flows.rs`・`task.rs`) |
| #182 | 通知の試験を、混んだ Mac でも落ちないようにする | 14 | 入れる |  |
| #181 | チケットに短い名前を付け、リードの呼び名とリソースモニターで使う | 792 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`access.rs`・`naming.rs`・`review.rs`・`server.rs`・`server/screen_conn.rs`)<br>保存する記録の形が変わる(`naming.rs`・`ticket.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/revisions.txt`・`schema/screen.json`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`auth.rs`・`server/phone.rs`) |
| #180 | 答え終えた質問のペインからの引用も、その質問のリードに入れる | 42 | 入れる |  |
| #179 | スマホからの操作の守り:端末の鍵での確かめ・段・時間切れ(できることは、まだ無い) | 1606 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server.rs`・`server/screen_conn.rs`)<br>依存の大きい版上げか、大きさの分からない変更(`getrandom 0.2.17 → 0.3.4`・`rand_core 0.6.4 → 0.9.5`・`thiserror 1.0.69 → 2.0.27`・`thiserror-impl 1.0.69 → 2.0.27`)<br>依存を足す(`data-encoding 2.12.0`・`futures-sink 0.3.34`・`futures-task 0.3.34`・`futures-util 0.3.34`・`ppv-lite86 0.2.21`・`r-efi 5.3.0`・`rand 0.9.5`・`rand_chacha 0.9.0`・`sha1 0.10.7`・`slab 0.4.12`・`tokio-tungstenite 0.28.0`・`tungstenite 0.28.0`・`utf-8 0.7.6`・`wasip2 1.0.4+wasi-0.2.12`・`wit-bindgen 0.57.1`・`zerocopy 0.8.66`・`zerocopy-derive 0.8.66`)<br>保存する記録の形が変わる(`operate.rs`・`phone.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/phone.json`・`schema/revisions.txt`・`schema/screen.json`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`operate.rs`・`phone.rs`・`server/operate.rs`・`server/phone.rs`) |
| #178 | スマホの登録を取り消したら、通知の届け先もその場で捨てる | 35 | **聞く** | 鍵・端末の登録・サインインに関わるファイルを変えている(`server/phone.rs`) |
| #177 | 通知:op が返らなければ1回で止めて窓口に知らせる | 222 | **聞く** | 鍵・端末の登録・サインインに関わるファイルを変えている(`push.rs`・`server/phone.rs`) |
| #176 | リソースモニターから、列のものを先に流す・取り下げる・止める | 761 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server/screen_conn.rs`)<br>保存する記録の形が変わる(`queue.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/revisions.txt`・`schema/screen.json`) |
| #175 | 答えるモードの質問を、ペインか新しいワークスペースに出す | 582 | 入れる |  |
| #174 | iPhone のアプリで、候補のチケットを「着手してよい」にできるようにする | 340 | **聞く** | 鍵・端末の登録・サインインに関わるファイルを変えている(`ios/Kit/Sources/GarenneKit/Door.swift`・`ios/Kit/Sources/GarenneKit/Mac.swift`) |
| #173 | 選んだエージェント・モデル・重さ・わけを、セッションと段に記録する | 440 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`review.rs`・`review_cmd.rs`・`server/screen_conn.rs`・`server/start.rs`・`session.rs`・`verify.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`flow.rs`・`server/flows.rs`・`server/steps.rs`・`workflow.rs`)<br>保存する記録の形が変わる(`flow.rs`・`pick.rs`・`session.rs`) |
| #172 | 答え待ちを iPhone に通知する | 1377 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server.rs`)<br>依存を足す(`base16ct 0.2.0`・`base64ct 1.8.3`・`const-oid 0.9.6`・`crypto-bigint 0.5.5`・`der 0.7.10`・`ecdsa 0.16.9`・`elliptic-curve 0.13.8`・`ff 0.13.1`・`getrandom 0.2.17`・`group 0.13.0`・`hmac 0.12.1`・`p256 0.13.2`・`pem-rfc7468 0.7.0`・`pkcs8 0.10.2`・`primeorder 0.13.6`・`rand_core 0.6.4`・`rfc6979 0.4.0`・`sec1 0.7.3`・`signature 2.2.0`・`spki 0.7.3`・`subtle 2.6.1`・`zeroize 1.9.2`)<br>保存する記録の形が変わる(`push.rs`)<br>守りに関わるファイルを変えている(`docs/SECURITY.md`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/phone.json`)<br>配る物の作り方・署名に関わるファイルを変えている(`flake.nix`・`ios/Garenne.xcodeproj/project.pbxproj`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`phone.rs`・`push.rs`・`server/phone.rs`・`ios/App/Bell.swift`・`ios/App/Garenne.entitlements`・`ios/Kit/Sources/GarenneKit/Door.swift`・`ios/Kit/Sources/GarenneKit/Mac.swift`) |
| #171 | 止まった作業の質問:本体を立て直しても続きから数え、窓口がいなければ人に聞く | 282 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`ask.rs`・`server/flows.rs`)<br>保存する記録の形が変わる(`server/tasks.rs`) |
| #170 | 右下の「重い処理」を押すと、リソースモニターと作業のキューを見せる | 1368 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server/screen_conn.rs`)<br>保存する記録の形が変わる(`load.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/revisions.txt`・`schema/screen.json`) |
| #169 | 止めるときは、親から先に合図を送る(途中で止めた仕事が、成功で終わらないように) | 61 | 入れる |  |
| #168 | シミュレーターは、人がよいと言ったときだけ立てる | 1044 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`client.rs`・`session.rs`・`windows.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`server/steps.rs`)<br>配る物の作り方・署名に関わるファイルを変えている(`scripts/ios.sh`) |
| #167 | iPhone のアプリで、あとに回したことが動きで分かるようにする | 243 | 入れる |  |
| #166 | 止まった作業の質問を、要るときだけ人に出し、文でも答えられるようにする | 983 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`ask.rs`・`flow.rs`・`scope.rs`・`server/flows.rs`・`task.rs`)<br>保存する記録の形が変わる(`flow.rs`・`task.rs`) |
| #165 | 作業が止まったときの質問を、いきなり読んでも分かる文にする | 1361 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`access.rs`・`server/screen_conn.rs`・`verify.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`ask.rs`・`flow.rs`・`gate.rs`・`server/flows.rs`・`server/steps.rs`・`task.rs`)<br>保存する記録の形が変わる(`flow.rs`・`task.rs`・`ticket.rs`・`verify.rs`) |
| #164 | 本体を入れ替えるとき、終わりかけの前の本体につないで、新しい本体を立てないままにしない | 73 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`client.rs`) |
| #163 | 使用量の表示に、期間の進み具合と消費のペースを出す | 579 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server.rs`・`server/screen_conn.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`schema/revisions.txt`・`schema/screen.json`) |
| #161 | routine が、使用量を聞くあいだに時刻が進んだ回を、古い数字で見送らないようにする | 140 | 入れる |  |
| #160 | 看板の速さの試しを直し、ふつうの版のアプリを試しに使えないようにする | 31 | 入れる |  |
| #159 | 看板に「マージ待ち」を出し、済みにした PR が取り消されたら窓口に知らせる | 280 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`server.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`github.rs`)<br>保存する記録の形が変わる(`server/reverts.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`server/reverts.rs`・`server/waits.rs`・`schema/revisions.txt`・`schema/screen.json`) |
| #158 | プロファイルの段階に、エージェントとモデルの候補を並べて書けるようにする | 319 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`review.rs`・`verify.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`server/steps.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`store.rs`) |
| #157 | 看板を軽くする:変わった札だけを描き直す | 245 | 入れる |  |
| #156 | 使用量のペースの計算を、1か所にまとめる | 284 | 入れる |  |
| #155 | 手元の組み立てで、途中のファイルを target に溜めない | 4 | 入れる |  |
| #154 | iPhone のアプリで質問に答え、1つのコマンドで iPhone に入れられるようにする | 1305 | **聞く** | 配る物の作り方・署名に関わるファイルを変えている(`scripts/ios-device.py`・`scripts/ios.sh`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`ios/Kit/Sources/GarenneKit/Door.swift`・`ios/Kit/Sources/GarenneKit/Mac.swift`) |
| #153 | サイドバーの「待っている」を無くし、答えた跡を答えるモードに出す | 511 | 入れる |  |
| #152 | 手元の検査を軽いものだけにし、重い2つは CI に任せる | 4 | **聞く** | 守りに関わるファイルを変えている(`.garenne/policy.toml`) |
| #151 | 答えるモード:いまどこにいるかを見せ、キーだけで選べるようにする | 567 | 入れる |  |
| #150 | CI に、署名付きの Nix のキャッシュを入れる(書くのは main だけ) | 220 | **聞く** | 守りに関わるファイルを変えている(`.github/nix-cache.pub`・`.github/workflows/cache.yml`・`.github/workflows/ci.yml`)<br>配る物の作り方・署名に関わるファイルを変えている(`flake.nix`・`scripts/ci-cache-key.sh`・`scripts/ci-cache.sh`) |
| #149 | チケットの済みを、PR のマージから本体が決める | 1007 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`access.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`server/gate_steps.rs`・`server/merge_steps.rs`・`task.rs`)<br>保存する記録の形が変わる(`task.rs`・`ticket.rs`) |
| #148 | サイドバーの「知らせ」を無くし、窓口が受け取れていないときだけ人に知らせる | 1283 | **聞く** | 保存する記録の形が変わる(`proto.rs`)<br>記録の書き方・読み方か、口の形に関わるファイルを変えている(`store.rs`・`schema/revisions.txt`・`schema/screen.json`) |
| #147 | Rust の組み立てを速くする:試験用のプロファイルと、デバッグ情報を減らす | 27 | **聞く** | 配る物の作り方・署名に関わるファイルを変えている(`flake.nix`) |
| #146 | 持ち手:端末の大きさを、最後に人が触った画面に合わせる | 580 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`crates/garenne-pty/src/client.rs`・`crates/garenne-pty/src/server.rs`) |
| #145 | エージェントの使う Codex を履歴に残さず、garenne review で頼めるようにする | 638 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`codex_gate.rs`・`review.rs`・`review_cmd.rs`・`verify.rs`・`windows.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`flow.rs`・`server/gate_steps.rs`・`server/steps.rs`)<br>保存する記録の形が変わる(`windows.rs`)<br>鍵・端末の登録・サインインに関わるファイルを変えている(`auth.rs`) |
| #144 | CI:Mac(aarch64-darwin)の検査も GitHub で流す | 17 | **聞く** | マージしてよいかの決まりに関わるファイルを変えている(`AGENTS.md`)<br>守りに関わるファイルを変えている(`.github/workflows/ci.yml`) |
| #143 | エージェントの立てるブラウザを、いつも窓なしにする | 1290 | **聞く** | だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている(`client.rs`・`server.rs`・`session.rs`・`windows.rs`・`windows/garenne-headless.cjs`・`wrap.rs`)<br>マージしてよいかの決まりに関わるファイルを変えている(`server/steps.rs`)<br>保存する記録の形が変わる(`windows.rs`) |

わけの中のファイルの名前は、`crates/garenne/src/` を省いた。
