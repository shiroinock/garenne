# 画面を動かして確かめる

`app/` を変えたときの手順(macOS だけ)。人が使っている Garenne.app には触らない。

## 1. 用意する

先に、[本体の手順](core.md)の「1. 用意する」と、「2. 確かめる」の 3 と「止まったワークフローを作る」を流す(メインエージェント・人が決める質問が無いと、画面の試しが空振りするため)。そのうえで、画面をビルドする。

```sh
[ -e app/Frameworks/GhosttyKit.xcframework ] || {
  mkdir -p app/Frameworks
  ln -s "$(git worktree list --porcelain | sed -n '1s/^worktree //p')/app/Frameworks/GhosttyKit.xcframework" app/Frameworks/
}
swift build --package-path app
```

GhosttyKit は、元のチェックアウトにあるものを使う(git は無視する)。そこにも無ければ作らず、確かめられなかったとする(作るのに長くかかる)。

## 2. 試しの手順を流す

デバッグのビルドには、自分で操作して窓を撮る試しの手順(`app/Sources/Garenne/Panes.swift` の `SelfTest`)が入っている。

- 画面は自分の窓を自分で撮る(`app/Sources/WindowShot`)ので、画面収録の許可は要らない。許可を求める窓が出たら、許可せずに、何が求めたかを note に書く。
- **試しは、人の画面に1度も出さない。** 窓は作ったときから壁紙の後ろに置かれ、アプリは手前に来られず、キー・カーソル・音・クリップボードも人から取らない(`app/Sources/Backstage`)。見えないところにあっても、窓は撮れる。`GARENNE_SELFTEST` を付け忘れても、エージェントが立てたデバッグのビルドは、同じように裏で動こうとし、音を止める部品が無いので、窓を作る前に終わる。
- **音も鳴らさない。** macOS の警告音は、AppKit のいろいろな所(受け手のいないキー・使えない状態のメニューのキーなど)から鳴るので、最後に通る関数を差し替える部品(`app/Sources/Hush`)を、`verify.sh app` がアプリに読み込ませる。鳴らそうとしたところは、記録に `BACKSTAGE 止めた 音 …` と、どこから呼んだかを付けて残り、`verify.sh app` の終わりに出る。だれも受けないキーを試しが送っている手がかりになる。人が使う Garenne.app には入らない
- `verify.sh app` は、裏にいるかを外から見張る(`trialwatch`。10ms ごと)。窓が壁紙より前に来るか、手前のアプリになると、その場で試しを止め、`WATCH BAD` を出して落ちる。**落ちたら流し直さず、メインエージェントに上げる。** 前に出るところを足したときは、`Backstage` で止める。`BACKSTAGE 止めた <道>` は、止めたところの記録で、不具合ではない。
- 動かす Mac の違いで結果が変わらないように、窓は、画面より大きくても頼んだ大きさにし、動きは減らさない(`Backstage` の `machine`)。もとの値は、記録の `BACKSTAGE この Mac:` に出る。
- ものを引く動きは、試しのあいだ、始まらない(`Backstage` の `holdDrags`)。引き始めは `Backstage.onDrag` で受け取る。`SELFTEST BAD 本物の引く動きが始まるところだった` が出たら、止める道が足りない(窓は出ていない)ので、`holdDrags` に足す。引く動きの通り道は macOS の版で変わるので、まだ見ていない版の Mac では、引かずに落ちる。GitHub の Mac で `kanban` が通ったら、`Backstage` の `seen` に版を足す。
- 試しのものが落ちると、macOS が人の画面にクラッシュのダイアログを出す。`verify.sh app` は、終わりに報告(`~/Library/Logs/DiagnosticReports`)を見て、増えていれば落ちる。これも流し直さず、メインエージェントに上げる。
- 裏の窓は、手前に無い窓の見た目で描かれる(窓のボタンや選んだものの色が灰色になり、窓の素材とガラスに後ろが透けない)。前に出して流すのは、ガラスの透け方や手前にあるときの色を変え、**人が目の前で「いま前に出してよい」と言ったときだけ**。`GARENNE_SELFTEST_FRONT='<言われた言葉>' scripts/verify.sh app …` と、その言葉をそのまま入れる(`1` は断る)。言われていないなら流さず、確かめられなかったとする。
- 画面を試すのに、`verify.sh app` のほかの道(`swift run`・`open`・`osascript`・`qlmanage`・Simulator.app・自分で書いたプログラム)を使わない。リリースのビルドは裏で動かせないので、立てない。
- `verify.sh app` は、試しが終わったら画面を閉じる。閉じたあとの様子を見たいときだけ、最後に `keep` を付けて残し、見終わったらすぐ `verify.sh stop` で止める。
- 置き場を分ければ、2つまで並べて流せる(3つ目は、空くのを待つ)。ただし、`status` と `desk` はほかの試しと並べない(ステータスバーを出すかの設定は、置き場を分けても同じところに残るため)。コマの間や時間を測るもの(`kanban`・`zoom`・`zoomback`・`image`・`kanban-speed`)は、1つずつ流す。
- `app/Sources/WindowShot` を変えたら、`swift test --package-path app` も流す。部品を直に呼ぶ小さなプログラムは作らない。段のコマンドが落ちると、それを立てた人の Garenne.app まで終わることがあった(直した版より前のものを人が使っているあいだは、まだ起きる。わけは `app/Package.swift`)。
- `app/Package.swift` のリンクの指定か GhosttyKit を変えたら、`swift build -c release --package-path app` のあと、`nm app/.build/release/Garenne | grep ' T _catch_exception_raise$'` に1行出ることを見る(デバッグのビルドでは、指定が無くても残るので分からない)。
- 撮れなかった画面は、記録に `SELFTEST BAD shot <名前> <わけ>` と出る。`noAnswer` は、macOS が答えなかったもので、流し直す。

```sh
scripts/verify.sh app <置き場> switcher
scripts/verify.sh app <置き場> asks 16
```

| 試し | 見るもの | 終わりと、見るところ |
|---|---|---|
| `switcher` | 切り替えの画面(⌘P) | `SELFTEST done`。`SELFTEST BAD` が無く、`desk` の行の `focused` がメインエージェントの ID |
| `palette` | コマンドパレット(⌘⇧P)と、メニューとの揃い | `SELFTEST done`。`SELFTEST BAD` が無い。撮ったもので、キーが右に揃い、使えないものが薄い。`layout.json` の無い、チケットと、メインエージェントが聞いている質問が1つずつはある置き場で流す(ペインが1枚のところから始め、チケットの詳細の上でも見るため) |
| `shortcuts` | ショートカットの一覧(⌘/)。どこで開いたか・後ろにキーが届かない・閉じたらキーが戻る | `SELFTEST done`。`SELFTEST BAD` が無い。用意は `palette` と同じで、`palette` の終わりにも同じものが動く。秒は 60。撮ったもの(`sheet-*`)で、文が切れず、いまいる所のキーが左上にある。`sheet-4-narrow` では、ほかの所のキーが無く、箱が窓からはみ出さない |
| `views` | 切り替えの画面の2つのビュー(エージェント・ターミナル)の行き来と大きさ、⌘W・⌘⇧W・ワークスペースを閉じるとき | `SELFTEST done`。`SELFTEST BAD` が無い。秒は 200。`5-narrow` と `5-narrow-palette` で、箱が窓からはみ出さない。その幅でも、止めて閉じる札と名前の札が出る(`narrow-asks`・`narrow-rename`)。デタッチの無い置き場で、実装の役のセッションを1つ立ててから流す。⌘W の動きを変えたら、次の全部で、閉じても止まらず ⌘P に出ることを見る:本体が立てたエージェント(`agent-kept`)、シェルで立てたエージェント(`shell-agent-kept`)、待っているだけのシェルと何かを動かしているシェル(`detached`・`infos`)、ワークスペースの最後のペイン(`last-pane`・`last-alive`)、ワークスペースごと(`space-kept`)。`picked` は、エージェントの行にポインタを置いたときの説明に、選んだものとわけが入っているか(説明の窓そのものは、裏では出せないので、文を記録に出す)。止めるほうは、`exec` で置き換わったシェル(`exec-asks`)とデタッチしたもの(`detached-asks`・`detached-shell-asks`)でも、先に聞くことを見る |
| `pause` | タスクリードを止めるときに、タスクを中断するかを聞く札(キャンセル・止めるだけ・わけを添えて中断)と、一覧の「中断中」・続きから始める | `SELFTEST done`。`SELFTEST BAD` が無い。秒は 90。撮ったもの(`1-ask`〜`4-resumed`)で、文が切れず、`3-paused` のタスクの行に「中断中」とわけが出る。先に `scripts/verify.sh kanban <置き場>` を流し、タスクリードに会話を持たせておく(`env.sh` で `CLAUDE_CONFIG_DIR` を置き場の中にし、タスクリードの ID で `$GARENNE_BIN conversation <会話>`・`turn begun`・`status idle` を流して、その会話の空の `.jsonl` を `projects/x` に置く) |
| `asks` | 人が決める質問に、選ばずに文だけで答える(断られる文・欄の説明・引っ込むこと・答えた跡) | `SELFTEST answered` の `asks` が空。`SELFTEST BAD` が無い(自動入力の候補の窓も出ていない)。先に、本体の手順の「止まったワークフローを作る」で、人に上げるところまで流す。そのあと `$GARENNE_BIN task show <タスク>` の「答えたこと」に「人の画面」と出て、ワークフローは止まったまま |
| `pictures` | 質問の説明に書かれた画像(その場に並ぶ・横のペインのビューワーで開く) | `SELFTEST done`。`SELFTEST BAD` が無い。先に、メインエージェントから `$GARENNE_BIN ask … --background -` で、画像の絶対パスを続けて2つ以上説明に書いて送っておく |
| `phone` | スマホの口の窓(メニューから開く・入れる・番号と QR・切る) | `SELFTEST done`。`SELFTEST BAD` が無い。先に `scripts/verify.sh phone <置き場>` を流し、口を入れていない置き場で流す。`SELFTEST phone` の行の番号で15秒のうちに登録すると(本体の手順の「スマホの口」)、番号がしまわれて端末が並ぶところ(`3-device`)も撮る |
| `phone-operate` | 端末に操作を許すボタンと、「操作中」の印・その一覧の見た目 | `SELFTEST done`。`SELFTEST BAD` が無い。様子は作ったもので、本体には何も頼まない(許さない)。絵の `1-devices`〜`5-narrow` を目で見る。確かめの札は、出すと人の画面に重なるので撮らない |
| `skills` | インストールの画面(メニューから開く・インストール・渡せないとき・外す)と、することがあるときだけ出るツールバーのボタン | `SELFTEST done`。`SELFTEST BAD` が無い。撮ったもの(`1-toolbar`〜`5-broken`)で、文が切れず、`4-toolbar-quiet` にボタンが無い |
| `notify` | 答えを待っているときの通知(本物は出さず、出すはずの文を記録に出す)と、押したときに開くところ | `SELFTEST done`。`SELFTEST BAD` が無い。`SELFTEST notify` の行に、背景・コマンド・ID が入っていない。撮ったもので、答えるモードが開き、いちばん下の質問が選ばれている |
| `zoom` | ワークスペースの一覧のズーム(遅くした動きを途中で撮る) | `SELFTEST done`。`SELFTEST BAD` が無い。`0-before` と `0-start` がぴったり重なる。`frames` は、動くあいだの描き直しの間 |
| `zoomback` | 一覧から戻るときのチラつき(ふつうの速さで閉じて、出たコマを全部録る) | `SELFTEST done`。`SELFTEST BAD` が無い。`dip` は広がり終わりに暗くなった量、`left` は重なったあとに残った差。秒は 180。先に、本体の手順の 3 のように、メインエージェントに通知を送っておく(読まない)。ロック中は流せない |
| `desk` | メインエージェントが通知を受け取れていないときの印(読んでいない・終わった・狭い窓・ステータスバーを消したとき)と、答えるモードの一覧の下に残る「答えたもの」 | `SELFTEST done`。`SELFTEST BAD` が無い。先に、新しい置き場で `scripts/verify.sh kanban <置き場>` を流す(終わりにメインエージェントを止めるので、置き場は使い回さない)。ほかの試しと並べない(ステータスバーの設定を変えるため) |
| `handed` | terrier から渡された資料(`garenne://quote`)を、メインエージェントの入力欄に引用で入れる・断るとき | `SELFTEST done` で、`BAD` が無い。先に、新しい置き場で `scripts/verify.sh handed <置き場>` を流す(本物の terrier は呼ばない)。秒は 40。リンクは自分あての Apple event で届けるので、macOS がリンクから Garenne.app を選ぶところは見ない |
| `prompt` | 本物の Claude Code と Codex の入力欄が空かの見分けと、引用の入り方(送信はしない) | `SELFTEST done` で、`BAD` が無い。撮ったもので、1行の引用が入力の印のすぐ後ろから始まり、続けた引用とのあいだの空行は1行だけで、どれもカーソルが空行の次の行の頭にある。先に、置き場の `files/prompt` に、立てるコマンドを1行ずつ書く(共用のものに触らない形で:`claude --setting-sources ''`、`codex --no-daemon -s read-only`。人が信用済みのフォルダで)。秒は 60。人の契約で立てるので、流すのは見分け方を変えたときだけ |
| `quote` | 選んだ文の引用(ターミナル・ビューワー・マウスを受けるプログラムの中。質問の文は `answer` で見る)と、断るとき | `SELFTEST done` で、`BAD` が無い。先に、置き場の `bin/claude` を `bin/claude.old` に変え、`scripts/verify-agent.py` を `bin/claude` に置いてから、実装の役のセッションを立て、人への質問を1つ送っておく(`$GARENNE_BIN ask`)。入った文は、置き場の `got-*.bin` に残る(`ESC[200~` と `ESC[201~` の間にあり、外に改行が無いこと)。クリップボードは、試しだけのものを使う(人のものは変わらない) |
| `status` | 下のステータスバー(使用量の色・ペース・古い・不明・狭い窓・消したとき・押したとき・詳細を開いたまま幅が変わったとき) | `SELFTEST done`。`SELFTEST BAD` が無い。バーのゲージの色は、裏でも見える。クリックして出る詳細のゲージは、前に出して流さないと灰色になる |
| `monitor` | リソースモニター(右下の印。本体から届いたもの・混んでいる・跳ねたところ・止める確かめ・断られたとき・空いている・記録が無い) | `SELFTEST done`。`SELFTEST BAD` が無い。`0-real` は本体が集めたもの、ほかは作りもの |
| `slides` | 読んでいない出来事の紙芝居(⌘⇧U。めくる・戻す・記録を出す・全部読む・終わり・狭い窓・ほかの全面の画面と入れ替わる) | `SELFTEST done`。`SELFTEST BAD` が無い。`0-real` は本体から届いたもの、ほかは作りもの(本体には何も頼まない)。秒は 60 |
| `slides-answer` | 紙芝居の1枚の上で、質問に答える(効果とくわしくの見え方・ひとことを書いているあいだの →・マウスで選んで答える・答えたあとの1枚) | `SELFTEST done`。`SELFTEST BAD` が無い。用意は `answer` と同じ。秒は 60 |
| `answer` | 答えるモード(⌘⇧A)の、いる列と場所の枠・キーだけで選ぶ(`k1`〜`k5` と `2-undo` が、その連続の絵)・答える・取り消す・あとで・ターミナルとの行き来・狭い窓 | `SELFTEST done`。`SELFTEST BAD` が無い。先に、新しい置き場で `scripts/verify.sh answer <置き場>` を流す。秒は 130。入った引用と画像の場所は、置き場の `got-*.bin` に残る(画像は1枚ずつ、別の貼り付けになる)。`borrow` と `close` は、ペインに出ているターミナルを借りて、閉じたら返すか |
| `answer-out` | 答えるモードから、質問をペイン(⌘D)と新しいワークスペース(⌘N)に移す(ターミナルのつなぎと書きかけが、そのまま移る)・質問のペインで選んで答える | `SELFTEST done`。`SELFTEST BAD` が無い。用意は `answer` と同じ。秒は 80 |
| `kanban-speed` | 看板の速さ(開く・閉じる・閉じているあいだに1件やほかのことが変わる・列を送る・1件が変わる・ほかのことが変わる・詳細への行き来) | `SELFTEST done`。`SELFTEST BAD` が無い。先に、新しい置き場で `scripts/verify.sh many <置き場>` を流す。秒は 150。人のアプリに近い速さで測れるように、`swift build --package-path app -c release -Xswiftc -DDEBUG --scratch-path app/.build/speed` で作り、`GARENNE_SELFTEST_APP=app/.build/speed/release/Garenne` を付け、`garenne queue run --alone --` に通す。`blocked` は主スレッドのいちばん長いふさがり、`late` は落ちたコマ、`cards` は描いた札の数。時間は Mac の負荷で大きく変わるので、直す前と後を同じときに交互に3回ずつ流して比べる。直す前の版には、比べたいファイルだけを前に戻し、札を数える行(`SelfTest.kanbanCards`)を残したものを使う。`kanban-loop` は開け閉めだけを繰り返し、記録に出る `pid` を `sample` で見る |
| `kanban` | 看板(⌘⇧J・窓の上の題)と詳細・その場で答える・定期の作業(⌘⇧T)・開け閉めの速さ | `SELFTEST done`。`SELFTEST BAD` が無い。先に、新しい置き場で `scripts/verify.sh kanban <置き場>` を流す。秒は 130。`keys-back` は、何度開け閉めしても、閉じたらペインがキーを受けるか。`click-*` は、窓が手前に無くても、どの列の札も1回のクリックで開くか。札を引く試しは、macOS の引く動きをふさいでから行う(下の `holdDrags`)。ふさげていなければ、引かずに `SELFTEST BAD` で落ちる。`withdrawn` は、TODO の札を候補の列に置くと、候補に戻るか。`withdrawn-menu` は右クリックから、`withdrawn-button` は詳細のボタンを押して戻すもの(サイドバーのボタンは、`board` の `unpick`)。`dragged` は、TODO の札を引いて置くと順が変わるか(引き始めと、置いたあとは本物。macOS がマウスを追うあいだだけを飛ばすので、人のマウスは動かない)。`frames` の行の `blocked` は、開け閉めのたびに主スレッドが続けてふさがった長さ |
| `image` | ビューワーの画像の拡大・縮小(見本は自分で作る) | `SELFTEST done`。`SELFTEST BAD` が無い。ピンチは合成した出来事で確かめ、窓をマウスの下に動かす。`SELFTEST skip` ならピンチは確かめられていない |
| `viewer` | ビューワーのツリーと、種類ごとの表示 | `SELFTEST done`。先に、見るファイル(`a.swift` を含む)を `$G/files/` に置く。秒は 80 |
| `1` | ペインを分けて閉じる・ワークスペース | `SELFTEST space2-gone`(秒は 17) |
| `detach` | デタッチして戻す | コードの `detach()` を見る。並びが読めないときにシェルを止めないことは、1回流したあとで、置き場の `layout.json` を読めない中身に書き替えて、もう1回流し、`kept mark=still-here` が出るのを見る |
| `keys` | Enter と Backspace を送る | `SELFTEST done`。何が届いたかはコードの `keys()` を見る |
| `search` | ペインの中の検索(cmd+F):さかのぼった分から見つかる・次と前・閉じたらキーがターミナルに戻る・分けて狭くなったとき・別画面(vim など)と、エージェントのペインでは出ている分だけ | `SELFTEST done`。`SELFTEST BAD` が無い。撮ったもので、選んだ一致の色が違い、欄がペインからはみ出さない。先に、メインエージェントを立てておく([本体の手順](core.md)の 3)。秒は 60 |

上のテストのうち、`scripts/verify-all.sh` の表にあるものが(`kanban-speed`・`prompt`・`pause` などは、表に無い)、毎晩、日本時間の午前4時17分ごろに、GitHub の Mac で main に対して動く(`.github/workflows/app-trial.yml` と `scripts/verify-all.sh`)。main の最新のコミットで、もう全部を動かしていれば(成功でも失敗でも)、その夜は動かさず、実行の記録に「変更が無いので動かさない」と出す。手で動かすときは(いつでも動く)、GitHub の画面の Actions から「App trial」を始め、1つか `all` を選ぶ。撮った画像と記録は1日で消えるので、失敗を調べるなら、その日のうちに取り出す。通ったか・秒数・BAD の行が、表で出る。絵は等倍で、窓も小さいので、細かい見た目は手元で見る。試しを足したり、用意や秒を変えたりしたら、`scripts/verify-all.sh` の表と、`.github/workflows/app-trial.yml` の選ぶものも直す。

`keys` は届いた文字を、`detach` は切り替えの試し(`switcher`)のあとに流したときの結果を、当てにしない(届いた文字は残らず、画面の並びは前の試しから残る)。

### 副エージェントを用意する

切り替えの画面(`switcher`)で、セッションの下に副エージェントが出るのを見るときに流す。`started_ms` は始まった時刻(ミリ秒)。

```sh
echo '{"running":[{"id":"a","title":"流れを調べる","kind":"Explore","started_ms":'$(($(date +%s) * 1000))'},{"id":"b","title":"中の仕事","kind":"general-purpose","started_ms":'$(($(date +%s) * 1000))',"parent":"a"}]}' |
  GARENNE_SESSION_ID=$s $GARENNE_BIN subagents
```

`{"running":[]}` を送ると消える。

## 3. 確かめる

1. どの変更でも `switcher` を流し、上の表のところと、撮った窓が崩れていないこと(文字が欠けていない、重なっていない)を見る。画像は必ず開いて見る。
2. 変えたところに当たるものだけを、上の表から選んで流す。表を頭から全部は流さない。試しの土台(`verify.sh`・`SelfTestShot.swift`・`WindowShot`)を変えたときも、使う口ごとに1つずつ(窓は `switcher`、吹き出しは `status`、録画は `zoomback`)でよい。
   - 前の回から直したところを確かめ直すときは、落ちたもの・確かめられなかったものと、直したところに当たるものだけを流す。最後のコミットの文(`git log -1`)に「実機チェック済み: <commit>」とあれば、`git diff <commit> HEAD` を自分で見て、その差分に当たるものだけを流す。差分に無いものは、前の回で済んだとして、答えに入れない。
   - 置き場は使い回す(`layout.json` の無い置き場が要るものだけ、新しく作る)。
3. 変えたところが試しの手順に無ければ、`scripts/verify.sh app <置き場> window 5` で立てたままにし、`scripts/verify.sh shot <置き場>` で撮る(いま出ている窓を全部撮り、場所を出す。何度でも撮れる)。`screencapture` は使わない(許可が要り、画面の全体を撮ると人の画面が写るため)。キーやマウスの操作が要り、試しの手順で動かせないものは、確かめられなかったとし、足りない試しの手順を note に書く。

**変更に関わるものだけを答えに入れる**(ほかに気付いたことは `noticed` で入れる)。「確かめられなかった」が1つでもあると、段は止まる。下で確かめられないとしているものも、変更に関わらなければ答えに入れない。

次のものは、変更に関わるなら、確かめられなかったとする。

- 日本語の IME(入力とキーの扱いを変えたとき。試しの手順では動かせない)。
- 本当に手前にあるときだけの動き(⌘Tab で戻ったとき、キーを受けている窓の色、ほかのアプリからのドラッグ、開いたメニュー)。裏では作れないので、人の手で確かめる。
- 窓を立てられない・撮れないとき(画面の無いところや sandbox の中で動いている)。

## 4. 証拠を残す

撮った画像と、`SELFTEST` の行の入った記録を証拠にする(場所は `scripts/verify.sh app` が出す)。

証拠に渡せるのは、空でないふつうのファイルだけ。「通った」に受け取れるものが1つも無いと、段が流し直しになる。答える前に、渡すファイルを `ls -l` で見る。

- フォルダは渡さない。録ったコマ(`zoomback`・`first-*`)は、見たものを数枚選んで、ファイルで渡す。
- 空のファイル(何も届かなかった `got-*.bin` など)は渡さない。空だったことは、文で書く。

## 5. 止める

`scripts/verify.sh stop <置き場>` で、画面も一緒に止まる。作った置き場の全部に流し、どれも「止まった」と出るのを見る。使い終わった置き場は、最後にまとめてでなく、そのつど止める。
