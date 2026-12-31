<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->

# Codex のクラウドの作業環境の用意と片付け

## 用意

1. ChatGPT の Codex の設定で、リポジトリの環境を作る。クラウドで作るコミットの作者は、環境変数 `GIT_AUTHOR_NAME`・`GIT_AUTHOR_EMAIL`・`GIT_COMMITTER_NAME`・`GIT_COMMITTER_EMAIL` で決まる。書かないと、本名とメールアドレスが入ることがある。
2. この Mac の `~/.config/garenne/environments.toml` に、その環境を足す。`id` は、環境の設定画面の URL の終わりにある ID(`%7E` は `~` に戻す)。リポジトリには書かない。

   ```toml
   [environment.garenne-cloud]
   kind = "codex-cloud"
   repo = "<持ち主>/<リポジトリ>"
   id = "<環境の ID>"
   ```
3. `garenne env check` で書き間違いが無いかを見て、`garenne env list` に出ることを確かめる。

## 片付け

設定を外すと、片付け終わるまで、残りが `garenne doctor` に出続け、3日続いたら、メインエージェントにも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、`garenne setup keep codex-cloud "<わけ>"` で、残すと書いておく。

1. `environments.toml` から、`kind = "codex-cloud"` の `[environment.…]` の節を、手で消す(ほかの作業環境も書いてあることがあるので、ファイルは消さない)。
2. **Codex のクラウドの環境**(ChatGPT の Codex の設定の「環境」):ほかで使っていなければ、環境を開いて消す。 済んだら `garenne setup done codex-cloud environment`。
