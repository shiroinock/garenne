# iPhone のアプリを動かして確かめる

`ios/` を変えたときの手順(Xcode のある Mac だけ)。人の iPhone と、人のシミュレーターには触らない。

## 1. 用意する

[本体の手順](core.md)の「1. 用意する」を流し、置き場(`$G`)を作る。窓口から人への質問を1つ2つ出しておく(`$GARENNE_BIN ask …`)。続けて:

```sh
scripts/verify.sh phone "$G"      # tailscaled の振り
scripts/ios.sh check              # つなぎと登録の試験と、組み立て
```

## 2. 確かめる

シミュレーターは、`scripts/ios.sh sim with <コマンド…>` の中だけで使える(窓は出ない)。下の手順を1つの台本に書き、`scripts/ios.sh sim with bash <台本>` で流す。`xcrun simctl` でじかに立てない:立ち上げるときに 100 を超えるプロセスが一度に動き、人の Mac が重くなる。

- 列には、頼まなくても「重い」で並ぶ。置き場の `env.sh` は、流す前でなく、台本の中で読む(読んだあとのシェルから流すと、置き場の列に並んでしまうので断る)。使うあいだは鍵を持つので、並べて流されても1つずつになる。
- 1台を使い回し、アプリとキーチェーンだけを試しごとに戻す。10 分使わなければ止まる。すぐ止めるなら `scripts/ios.sh sim off`。
- 立てたか使い回したか・使えるまでの秒数・前後の負荷が、`~/.local/state/garenne/ios-sim/uses.jsonl` に残る。

シミュレーターにはカメラが無いので、QR の中身は環境変数で渡す。シミュレーターからのつなぎは、`$G/peer` に書いた相手(`phone`・`mac`・`other`。無ければ `phone`)からのものとして扱われる。

1. `scripts/ios.sh sim run "$G"` で立ち上げ、数秒待って `scripts/ios.sh sim shot <証拠のフォルダ>/1-pair.png` で撮る。登録の画面が出る。
2. `GARENNE_TRIAL_GO= scripts/ios.sh sim run "$G" pair`:つなぐ先と番号を見せて、押すまで登録しない(`$G` の `phone.jsonl` に `paired` が増えない)。
3. `scripts/ios.sh sim run "$G" pair`:登録まで進み、質問の一覧が出る。人の番の質問だけが並び、リードの番のものは出ない。
4. `scripts/ios.sh sim run "$G"`:立ち上げ直しても、登録が残っていて一覧が出る。
5. 質問を1つ足すか答えると、4秒ほどで一覧が変わる。
6. 画面用の口(`$G/screen.sock`)から `phone_switch` で切ると、一覧は残ったまま、下に「Mac の garenne が待っていない」と出る(試しの口は、入れ直すとポートが変わるので、同じ登録ではつながり直さない。戻るところは `scripts/ios.sh check` の試験が見る)。
7. 画面用の口から `phone_remove` で端末を取り消すと、登録の画面に戻り、わけが出る。

8. `GARENNE_TRIAL_SHOW` で、立ち上げたあとに開くところを選べる(質問を2つ以上出しておく)。`run` はいちばん上の質問、`write` は文で答える欄、`answer` はいちばん上の質問に最初の選択肢で答えるところまで進む(本当に答える)。
   - `answer` のあと、`$GARENNE_BIN asks` から、5秒は消えず、そのあと消える。取り消しの帯が出ても消えても、上の部品の位置が変わらない。
   - `answer` のあと、5秒のうちに `xcrun simctl launch "${IOS_SIM_TURN% *}" com.apple.Preferences` でほかのアプリに替えると、すぐに消える。
   - 開いて止まったあと、アプリの CPU の時間(`ps -o time=`)が増え続けない(描き直しが止まらない不具合を、撮ったものだけでは見落とす)。

払う動きと、取り消しを押すところは、`simctl` では触れないので、確かめられなかったとする(流れは `scripts/ios.sh check` の試験が見る)。本物の Tailscale と、カメラ、100.64.0.0/10 への http は、シミュレーターでは確かめられなかったとする。

## 3. 止める

```sh
scripts/verify.sh stop "$G"
```
