<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->

# iPhone の通知の用意と片付け

## 用意

1. iPhone をつなぎ、Xcode の ▶ で、アプリを入れる。アプリの ID と、その Push Notifications は、Xcode が自動で作る(先に Apple のサイトを開いても、まだ無い)。
2. アプリを開いて Mac に登録し、通知を許す。
3. Apple の開発者サイトの Keys で、APNs の鍵(Sandbox、このアプリだけ)を作り、鍵のファイル(`.p8`)を落とす。落とせるのは1回だけ。
4. 1Password に、鍵のファイルと、鍵の ID・Team ID を入れる。
5. `~/.config/garenne/push.env.tpl` に、鍵の場所を書く。値そのものを書くと断る。

   ```sh
   GARENNE_APNS_KEY=op://<ボルト>/<アイテム>/key.p8
   GARENNE_APNS_KEY_ID=op://<ボルト>/<アイテム>/key_id
   GARENNE_APNS_TEAM_ID=op://<ボルト>/<アイテム>/team_id
   ```
6. 1Password の `op` を、確かめを出さずにサービスアカウントで動かすスクリプトを用意する(もうあれば、それを使う)。トークンをキーチェーンなどから取り出して、本物の `op` に渡す。シェルの環境にだけ入れても、もう動いている本体には渡らない。人のサインインは使わない。
7. `~/.config/garenne/push.toml` に、そのスクリプトの場所を書く。

   ```toml
   op = "/opt/bin/op"
   ```
8. `garenne push-check` で、鍵を読めて署名できるかを確かめる(何も送らない)。通ったら、落とした `.p8` は、ゴミ箱に入れて空にしてよい。

## 片付け

設定を外すと、片付け終わるまで、残りが `garenne doctor` に出続け、3日続いたら、メインエージェントにも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、`garenne setup keep push "<わけ>"` で、残すと書いておく。

1. `garenne setup remove push` で、この Mac から消すもの(`push.toml`・`push.env.tpl`・`push.json`・`push.stopped`)を見て、`--yes` を付けて消す。
2. **APNs の鍵**(Apple の開発者サイトの Keys):鍵を開いて Revoke を押す(戻せない。ほかで使っていないかを、先に確かめる)。 済んだら `garenne setup done push apple-key`。
3. **鍵を入れたアイテム**(1Password):鍵を無効にしたあとで、アイテムを消す。 済んだら `garenne setup done push 1password`。
4. **`op` を呼ぶスクリプトと、サービスアカウントのトークン**(設定に書いた場所と、トークンの置き場(キーチェーンなど)):通知のためだけに作ったものなら、1Password のサイトでサービスアカウントを消し、トークンとスクリプトも消す。ほかでも使っているなら、そのままでよい。 済んだら `garenne setup done push op`。
5. **落とした鍵のファイル(.p8)**(落とした Mac の「ダウンロード」など):残っていれば、ゴミ箱に入れて空にする。 済んだら `garenne setup done push p8`。
6. **通知の許し**(iPhone の「設定」→「通知」):このアプリの通知を切る(アプリを消したなら、要らない)。 済んだら `garenne setup done push iphone`。
7. **アプリの ID の Push Notifications**(Apple の開発者サイトの Identifiers):アプリも使わなくなるなら、外すか、アプリの ID ごと消す。アプリを使い続けるなら、そのままでよい(外しても、Xcode が足し直す)。 済んだら `garenne setup done push app-id`。
