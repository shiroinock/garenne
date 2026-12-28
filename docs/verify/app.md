# 画面を動かして確かめる

`app/` を変えたときの手順(macOS だけ)。人が使っている Garenne.app には触らない。

## 1. 用意する

先に、[本体の手順](core.md)の「1. 用意する」と、「2. 確かめる」の 3 と「止まったワークフローを作る」を流す(窓口・人が決める質問が無いと、画面の試しが空振りするため)。そのうえで、画面をビルドする。

```sh
[ -e app/Frameworks/GhosttyKit.xcframework ] || {
  mkdir -p app/Frameworks
  ln -s "$(git worktree list --porcelain | sed -n '1s/^worktree //p')/app/Frameworks/GhosttyKit.xcframework" app/Frameworks/
}
swift build --package-path app
```

GhosttyKit は、元のチェックアウトにあるものを使う(git は無視する)。そこにも無ければ作らず、確かめられなかったとする(作るのに長くかかる)。

## 2. 試しの手順を流す

デバッグのビルドには、自分で操作して窓を撮る試しの手順(`app/Sources/Garenne/Panes.swift` の `SelfTest`)が入っている。人が Mac を使っていれば、短いあいだ窓が前に出る。

```sh
scripts/verify.sh app <置き場> switcher
scripts/verify.sh app <置き場> asks 16
```

| 試し | 見るもの | 終わりと、見るところ |
|---|---|---|
| `switcher` | 切り替えの画面(⌘P) | `SELFTEST done`。`SELFTEST BAD` が無く、`desk` の行の `focused` が窓口の ID |
| `asks` | 人が決める質問への答え | `SELFTEST answered`。`SELFTEST BAD` が無い(自動入力の候補の窓が出ていない)。そのあと `$GARENNE_BIN task show <タスク>` の「答えたこと」に「人の画面」と出る |
| `pictures` | 質問の説明に書かれた画像(その場に並ぶ・押すと横のペインのビューワーで開く) | `SELFTEST done`。`SELFTEST BAD` が無い。先に、窓口から `$GARENNE_BIN ask … --background -` で、画像の絶対パスを続けて2つ以上説明に書いて送っておく |
| `notify` | 答えを待っているときの通知(本物は出さず、出すはずの文を記録に出す)と、押したときに開くところ | `SELFTEST done`。`SELFTEST BAD` が無い。`SELFTEST notify` の行に、背景・コマンド・ID が入っていない。撮ったもので、いちばん下の質問に枠が付いている |
| `sidebar` | 右のサイドバー(開け閉め・キー・幅・狭い窓・閉じているあいだ) | `SELFTEST done`。`SELFTEST BAD` が無い。先に、下の「チケットと routine を用意する」を流し、`layout.json` の無い置き場で流す(ペインが1枚のところから始めるため) |
| `zoom` | ワークスペースの一覧のズーム(遅くした動きを途中で撮る) | `SELFTEST done`。`SELFTEST BAD` が無い。`0-before` と `0-start` がぴったり重なる。`frames` は、動くあいだの描き直しの間 |
| `zoomback` | 一覧から戻るときのチラつき(ふつうの速さで閉じて、出たコマを全部録る) | `SELFTEST done`。`SELFTEST BAD` が無い。`dip` は広がり終わりに暗くなった量、`left` は重なったあとに残った差。秒は 120。画面を録るので、ロック中は流せない |
| `first-board`・`first-inbox` | 立ち上げてから初めてサイドバーを開くとき(タブごとに2回・ほかのタブのあと・閉じてすぐ) | `SELFTEST done`。`first` の行の `sliding` は滑っているあいだの、`after` は着いたあとの、いちばん長いコマの間。`blocked` は主スレッドが続けてふさがった長さ(ロック中でも出る)。先に、`ticket add` と `notify` でチケットと知らせを40件ほど入れておく。終わりに、骨組みが出る開き方の全コマを、タブごとのフォルダに書き出す |
| `quote` | 選んだ文の引用(ターミナル・ビューワー・知らせ・マウスを受けるプログラムの中)と、断るとき | `SELFTEST done` で、`BAD` が無い。先に、置き場の `bin/claude` を `bin/claude.old` に変え、`scripts/verify-agent.py` を `bin/claude` に置いてから、実装の役のセッションを立て、窓口に知らせを1つ送っておく。入った文は、置き場の `got-*.bin` に残る(`ESC[200~` と `ESC[201~` の間にあり、外に改行が無いこと)。クリップボードは、終わりに元へ戻す |
| `status` | 下のステータスバー(使用量の色・古い・不明・狭い窓・消したとき・押したとき) | `SELFTEST done`。`SELFTEST BAD` が無い |
| `slide` | サイドバーの滑り込みとガラス(遅くした動きを途中で撮る) | `SELFTEST done`。`SELFTEST BAD` が無い。`timing` は、押してから動き出すまで(`first`)・着くまで(`arrived`)・ターミナルの大きさが変わった時刻(`resized`。1回だけ)と、描き直しの間。用意は `sidebar` と同じ |
| `board` | チケットと routine の一覧(⌘⇧T) | `SELFTEST done`。`SELFTEST BAD` が無い。先に、下の「チケットと routine を用意する」を流し、秒は 32 |
| `kanban` | 看板(⌘⇧J・窓の上の題)と詳細・その場で答える・開け閉めの速さ | `SELFTEST done`。`SELFTEST BAD` が無い。先に、新しい置き場で `scripts/verify.sh kanban <置き場>` を流す。秒は 60。窓は画面の外に置き、絵は自分で描いて書き出すので、人の前に出ず、画面収録の許可も要らない(ガラスとターミナルは写らない)。`frames` の行の `blocked` は、開け閉めのたびに主スレッドが続けてふさがった長さ |
| `image` | ビューワーの画像の拡大・縮小(見本は自分で作る) | `SELFTEST done`。`SELFTEST BAD` が無い。ピンチは合成した出来事で確かめ、窓をマウスの下に動かす。`SELFTEST skip` ならピンチは確かめられていない |
| `viewer` | ビューワーのツリーと、種類ごとの表示 | `SELFTEST done`。先に、見るファイル(`a.swift` を含む)を `$G/files/` に置く。秒は 70 |
| `1` | ペインを分けて閉じる・ワークスペース | `SELFTEST space2-gone`(秒は 17) |
| `detach` | デタッチして戻す | コードの `detach()` を見る |
| `keys` | Enter と Backspace を送る | `SELFTEST done`。何が届いたかはコードの `keys()` を見る |

`keys` は届いた文字を、`detach` は切り替えの試し(`switcher`)のあとに流したときの結果を、当てにしない(届いた文字は残らず、画面の並びは前の試しから残る)。

### チケットと routine を用意する

候補が1つと、オフの routine が1つ要る(本体の手順の「止まったワークフローを作る」で作った `$G/repo` を使う)。

```sh
s=$($GARENNE_BIN start claude --role implement --cwd "$G/work" hi)
GARENNE_SESSION_ID=$s $GARENNE_BIN ticket add 試しの候補 --cwd "$G/repo" --body 説明
mkdir -p "$G/config/garenne/routines"
printf 'title = "手入れ"\ngoal = "直す"\nwhen = "FREQ=WEEKLY;BYDAY=SA;BYHOUR=10"\nrepo = "%s"\n' "$G/repo" > "$G/config/garenne/routines/care.toml"
```

### 副エージェントを用意する

切り替えの画面(`switcher`)で、セッションの下に副エージェントが出るのを見るときに流す。`started_ms` は始まった時刻(ミリ秒)。

```sh
echo '{"running":[{"id":"a","title":"流れを調べる","kind":"Explore","started_ms":'$(($(date +%s) * 1000))'},{"id":"b","title":"中の仕事","kind":"general-purpose","started_ms":'$(($(date +%s) * 1000))',"parent":"a"}]}' |
  GARENNE_SESSION_ID=$s $GARENNE_BIN subagents
```

`{"running":[]}` を送ると消える。

## 3. 確かめる

1. どの変更でも `switcher` を流し、上の表のところと、撮った窓が崩れていないこと(文字が欠けていない、重なっていない)を見る。画像は必ず開いて見る。
2. 変えたところに当たるものを、上の表から選んで流す。
3. 変えたところが試しの手順に無ければ、`scripts/verify.sh app <置き場> window 5` で立てたままにし、出た窓の番号を `screencapture -x -o -l <番号> <ファイル>` で撮る。画面の全体は撮らない(人の画面が写るため)。キーやマウスの操作が要り、試しの手順で動かせないものは、確かめられなかったとし、足りない試しの手順を note に書く。

**変更に関わるものだけを答えに入れる**(ほかに気付いたことは `noticed` で入れる)。「確かめられなかった」が1つでもあると、段は止まって人に聞く。下で確かめられないとしているものも、変更に関わらなければ答えに入れない。

次のものは、変更に関わるなら、確かめられなかったとする。

- 日本語の IME(入力とキーの扱いを変えたとき。試しの手順では動かせない)。
- 窓を立てられない・撮れないとき(画面の無いところや sandbox の中で動いている、画面収録の許可が無い)。

## 4. 証拠を残す

撮った画像と、`SELFTEST` の行の入った記録を証拠にする(場所は `scripts/verify.sh app` が出す)。

## 5. 止める

`scripts/verify.sh stop <置き場>` で、画面も一緒に止まる。
